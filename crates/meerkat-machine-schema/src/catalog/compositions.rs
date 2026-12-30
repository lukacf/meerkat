// Scoped clippy allows: the helpers below (comp_id, mach_id, act_id, …) use
// `expect()` on hand-authored DSL slugs that parse at construction time. A
// failure here is a DSL-slug authoring bug, never reachable from wire input.
// Inlining `parse(...).expect(...)` at every catalog entry would drown the
// composition definitions in boilerplate. Scope is the whole file because
// every composition builder uses these helpers.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;

use crate::{
    ActorKind, ActorSchema, ClosurePolicy, CommsTrustAuthorityOperation,
    CommsTrustAuthorityProtocol, CommsTrustAuthoritySourceKind, CompositionDriver,
    CompositionDriverRustBinding, CompositionInvariant, CompositionInvariantKind,
    CompositionSchema, CompositionStateLimits, CompositionTransactionPlan, CompositionWitness,
    CompositionWitnessField, CompositionWitnessInput, CompositionWitnessState,
    CompositionWitnessTransition, CompositionWitnessTransitionOrder, DriverDispatchRoute,
    DriverRefusalClosure, DriverRefusalFieldBinding, DriverRefusalFieldSource,
    DurableMarkerFieldBinding, DurableMarkerProtocol, DurableMarkerRelationProtocol,
    EffectHandoffProtocol, EffectTeardownClass, EntryInput, Expr, FeedbackFieldBinding,
    FeedbackFieldSource, FeedbackInputRef, HandleBridgeFeedbackBinding, MachineInstance,
    ProtocolGenerationMode, ProtocolHelperReturnShape, ProtocolRustBinding, Route,
    RouteBindingSource, RouteDelivery, RouteFieldBinding, RouteTarget, RouteTargetKind,
    RouteVariantId, TeardownObligationClass, WatchedEffect,
};

// Short-named typed-identity constructors used throughout this module.
//
// Every kernel-level identity (`MachineId`, `MachineInstanceId`, `ActorId`, …)
// is validated via `parse()`. The catalog entries below are compile-time-known
// slugs — authoring them as `identity::Thing::parse(...).expect(...)` inline
// would drown the composition definitions in boilerplate, so we route every
// construction site through these one-line helpers. A panic here is a
// hand-authored DSL-slug bug, never reachable from wire input.
use crate::identity::{
    ActorId, CompositionDriverId, CompositionId, CompositionWitnessId, EffectVariantId,
    EntryInputId, EnumTypeId, EnumVariantId, FieldId, InputVariantId, MachineId, MachineInstanceId,
    PhaseId, ProtocolId, RouteId, StorePrimitiveId, TransactionPlanId, TransactionTriggerId,
    TransitionId,
};

fn comp_id(s: &str) -> CompositionId {
    CompositionId::parse(s).expect("valid composition slug")
}
fn driver_id(s: &str) -> CompositionDriverId {
    CompositionDriverId::parse(s).expect("valid composition-driver slug")
}
fn tx_plan_id(s: &str) -> TransactionPlanId {
    TransactionPlanId::parse(s).expect("valid transaction-plan slug")
}
fn tx_trigger_id(s: &str) -> TransactionTriggerId {
    TransactionTriggerId::parse(s).expect("valid transaction-trigger slug")
}
fn store_primitive_id(s: &str) -> StorePrimitiveId {
    StorePrimitiveId::parse(s).expect("valid store-primitive slug")
}
fn witness_id(s: &str) -> CompositionWitnessId {
    CompositionWitnessId::parse(s).expect("valid witness slug")
}
fn entry_input_id(s: &str) -> EntryInputId {
    EntryInputId::parse(s).expect("valid entry-input slug")
}
fn mach_id(s: &str) -> MachineId {
    MachineId::parse(s).expect("valid machine slug")
}
fn mi_id(s: &str) -> MachineInstanceId {
    MachineInstanceId::parse(s).expect("valid machine-instance slug")
}
fn act_id(s: &str) -> ActorId {
    ActorId::parse(s).expect("valid actor slug")
}
fn iv_id(s: &str) -> InputVariantId {
    InputVariantId::parse(s).expect("valid input-variant slug")
}
fn ev_id(s: &str) -> EffectVariantId {
    EffectVariantId::parse(s).expect("valid effect-variant slug")
}
fn fld_id(s: &str) -> FieldId {
    FieldId::parse(s).expect("valid field slug")
}
fn enum_type_id(s: &str) -> EnumTypeId {
    EnumTypeId::parse(s).expect("valid enum-type slug")
}
fn enum_variant_id(s: &str) -> EnumVariantId {
    EnumVariantId::parse(s).expect("valid enum-variant slug")
}
fn route_id(s: &str) -> RouteId {
    RouteId::parse(s).expect("valid route slug")
}
fn protocol_id(s: &str) -> ProtocolId {
    ProtocolId::parse(s).expect("valid protocol slug")
}
#[allow(dead_code)]
fn phase_id(s: &str) -> PhaseId {
    PhaseId::parse(s).expect("valid phase slug")
}
#[allow(dead_code)]
fn transition_id(s: &str) -> TransitionId {
    TransitionId::parse(s).expect("valid transition slug")
}

/// Typed route-variant constructor that pairs a [`RouteTargetKind`] with
/// the matching [`InputVariantId`] or [`SignalVariantId`]. Every catalog
/// author expresses an input/signal target slug through this helper.
fn rv(kind: RouteTargetKind, slug: &str) -> crate::RouteVariantId {
    match kind {
        RouteTargetKind::Input => crate::RouteVariantId::Input(
            InputVariantId::parse(slug).expect("valid input-variant slug"),
        ),
        RouteTargetKind::Signal => crate::RouteVariantId::Signal(
            crate::identity::SignalVariantId::parse(slug).expect("valid signal-variant slug"),
        ),
    }
}

pub fn schedule_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("schedule_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("schedule"),
                machine_name: mach_id("ScheduleLifecycleMachine"),
                actor: act_id("schedule_authority"),
            },
            MachineInstance {
                instance_id: mi_id("occurrence"),
                machine_name: mach_id("OccurrenceLifecycleMachine"),
                actor: act_id("occurrence_authority"),
            },
        ],
        actors: vec![
            machine_actor("schedule_authority"),
            machine_actor("occurrence_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            route(
                "revision_supersede_enters_occurrence_authority",
                "schedule",
                "SupersedePendingOccurrences",
                "occurrence",
                RouteTargetKind::Input,
                "Supersede",
                &[
                    bind("superseded_by_revision", "superseding_revision"),
                    bind("at_utc_ms", "at_utc_ms"),
                ],
            ),
            // Reciprocal ack (wave-d D-f): once an occurrence absorbs
            // Supersede it emits OccurrencesSuperseded, routed back to
            // the schedule as ConfirmOccurrencesSuperseded so the
            // schedule authority observes which occurrences actually
            // superseded rather than inferring it from the outbound
            // route alone.
            route(
                "occurrence_supersede_ack_returns_to_schedule",
                "occurrence",
                "OccurrencesSuperseded",
                "schedule",
                RouteTargetKind::Input,
                "ConfirmOccurrencesSuperseded",
                &[
                    bind("occurrence_id", "occurrence_id"),
                    bind("superseding_revision", "superseding_revision"),
                ],
            ),
        ],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![
            transaction_plan(
                "transactional_claim",
                "claim_due_occurrences",
                "store-backed claim uses authoritative store time plus durable lease state",
                "ScheduleStore::claim_due_occurrences",
                &[],
            ),
            transaction_plan(
                "revision_supersede_and_replan",
                "update_schedule_revision",
                "revision-affecting schedule updates (including deletion) supersede all outstanding nonterminal occurrences of the schedule from older revisions at commit time, including overdue Pending and in-flight Claimed/Dispatching/AwaitingCompletion, through typed occurrence Supersede and reciprocal OccurrencesSuperseded -> ConfirmOccurrencesSuperseded acknowledgement; supersession does not promise cancellation of already-dispatched external work",
                "ScheduleStore::commit_schedule_mutation",
                &[],
            ),
        ],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "schedule_revision_supersede_route_present".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("schedule"),
                    effect_variant: ev_id("SupersedePendingOccurrences"),
                    to_machine: mi_id("occurrence"),
                    input_variant: rv(RouteTargetKind::Input, "Supersede"),
                },
                statement: "revision-affecting schedule edits enter occurrence authority through the explicit supersede route".into(),
                references_machines: vec![mi_id("schedule"), mi_id("occurrence")],
                references_actors: vec![act_id("schedule_authority"), act_id("occurrence_authority")],
            },
            CompositionInvariant {
                name: "superseded_occurrence_originates_from_schedule_revision".into(),
                kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                    route_name: route_id("revision_supersede_enters_occurrence_authority"),
                    to_machine: mi_id("occurrence"),
                    input_variant: rv(RouteTargetKind::Input, "Supersede"),
                    from_machine: mi_id("schedule"),
                    effect_variant: ev_id("SupersedePendingOccurrences"),
                },
                statement: "observed occurrence.Supersede inputs delivered on revision_supersede_enters_occurrence_authority originate from schedule.SupersedePendingOccurrences; this route-scoped provenance invariant neither proves sweep completeness nor excludes other typed Supersede ingress".into(),
                references_machines: vec![mi_id("schedule"), mi_id("occurrence")],
                references_actors: vec![act_id("schedule_authority"), act_id("occurrence_authority")],
            },
            // Wave-d D-f: reciprocal ack closes the supersede loop.
            CompositionInvariant {
                name: "occurrence_supersede_ack_route_present".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("occurrence"),
                    effect_variant: ev_id("OccurrencesSuperseded"),
                    to_machine: mi_id("schedule"),
                    input_variant: rv(RouteTargetKind::Input, "ConfirmOccurrencesSuperseded"),
                },
                statement: "the occurrence authority's supersede-consumption ack returns to the schedule authority through the reciprocal route so the schedule observes completion".into(),
                references_machines: vec![mi_id("schedule"), mi_id("occurrence")],
                references_actors: vec![act_id("schedule_authority"), act_id("occurrence_authority")],
            },
        ],
        witnesses: vec![
            revision_supersede_route_witness(),
            occurrence_supersede_ack_route_witness(),
            pause_resume_without_revision_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// Durable two-store delivery composition for detached-job outbox entries.
///
/// The outbound route is enqueued because job terminalization and the runtime
/// inbox cannot share a database transaction. The runtime machine mints or
/// reuses the durable sequence; only its committed/reused acknowledgement is
/// routed back to `MarkDeliveryApplied`.
///
/// The library delivery owner realizes both enqueued routes. The job service
/// signals it after each store commit that carries `TerminalCommitted` or
/// `NotificationCommitted`; it then commits the runtime delivery and feeds the
/// committed/reused acknowledgement back to the job. A commit made by another
/// process is found by the owner's boot/attach reconcile read of the pending
/// outbox, never by polling. A generated driver replaces the hand projector:
/// #1762.
pub fn job_runtime_delivery_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("job_runtime_delivery"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("job"),
                machine_name: mach_id("DetachedJobMachine"),
                actor: act_id("job_authority"),
            },
            MachineInstance {
                instance_id: mi_id("runtime_delivery"),
                machine_name: mach_id("RuntimeDeliveryMachine"),
                actor: act_id("runtime_delivery_authority"),
            },
        ],
        actors: vec![
            machine_actor("job_authority"),
            machine_actor("runtime_delivery_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            Route {
                name: route_id("job_terminal_enters_runtime_inbox"),
                from_machine: mi_id("job"),
                effect_variant: ev_id("TerminalCommitted"),
                to: RouteTarget::new(
                    mi_id("runtime_delivery"),
                    rv(RouteTargetKind::Input, "CommitDelivery"),
                ),
                // The runtime delivery is keyed by the job-local outbox key that
                // the acknowledgement must return to the job ("terminal" for the
                // terminal entry). Production namespaces the runtime id
                // (`JobOutboxEntry::runtime_delivery_id`: the job id) and its
                // projector acknowledges by sequence, with the job service
                // resolving the same local key; for the single job in this
                // composition the two keys are in bijection.
                bindings: vec![
                    RouteFieldBinding {
                        to_field: fld_id("delivery_id"),
                        source: RouteBindingSource::Literal(Expr::String("terminal".into())),
                    },
                    bind("source_sequence", "delivery_sequence"),
                ],
                delivery: RouteDelivery::Enqueue,
                teardown: None,
            },
            Route {
                name: route_id("job_notification_enters_runtime_inbox"),
                from_machine: mi_id("job"),
                effect_variant: ev_id("NotificationCommitted"),
                to: RouteTarget::new(
                    mi_id("runtime_delivery"),
                    rv(RouteTargetKind::Input, "CommitDelivery"),
                ),
                // Keyed by the job-local notification id for the same reason as
                // the terminal route: the acknowledgement returns it to the job
                // (production runtime id: `<job>:notification:<id>`).
                bindings: vec![
                    bind("delivery_id", "notification_id"),
                    bind("source_sequence", "delivery_sequence"),
                ],
                delivery: RouteDelivery::Enqueue,
                teardown: None,
            },
            Route {
                name: route_id("runtime_delivery_commit_acknowledges_job_outbox"),
                from_machine: mi_id("runtime_delivery"),
                effect_variant: ev_id("DeliveryCommitted"),
                to: RouteTarget::new(
                    mi_id("job"),
                    rv(RouteTargetKind::Input, "MarkDeliveryApplied"),
                ),
                bindings: vec![
                    bind("delivery_id", "delivery_id"),
                    bind("delivery_sequence", "source_sequence"),
                ],
                delivery: RouteDelivery::Enqueue,
                teardown: None,
            },
            Route {
                name: route_id("runtime_delivery_reuse_acknowledges_job_outbox"),
                from_machine: mi_id("runtime_delivery"),
                effect_variant: ev_id("DeliveryReused"),
                to: RouteTarget::new(
                    mi_id("job"),
                    rv(RouteTargetKind::Input, "MarkDeliveryApplied"),
                ),
                bindings: vec![
                    bind("delivery_id", "delivery_id"),
                    bind("delivery_sequence", "source_sequence"),
                ],
                delivery: RouteDelivery::Enqueue,
                teardown: None,
            },
        ],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![
            transaction_plan(
                "job_result_and_outbox",
                "commit_job_delivery",
                "job delivery payload and pending outbox row commit atomically under generated job authority",
                "DetachedJobStore::compare_and_swap",
                &[],
            ),
            transaction_plan(
                "runtime_delivery_identity_and_sequence",
                "commit_runtime_delivery",
                "runtime delivery identity, generated sequence authority, and inbox row commit atomically",
                "RuntimeStore::compare_and_swap_runtime_delivery_authority",
                &[
                    "job_terminal_enters_runtime_inbox",
                    "job_notification_enters_runtime_inbox",
                ],
            ),
            transaction_plan(
                "job_outbox_acknowledgement",
                "acknowledge_runtime_delivery",
                "job outbox acknowledgement commits only after the runtime insert or exact replay succeeds",
                "DetachedJobStore::compare_and_swap",
                &[
                    "runtime_delivery_commit_acknowledges_job_outbox",
                    "runtime_delivery_reuse_acknowledges_job_outbox",
                ],
            ),
        ],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "job_terminal_reaches_runtime_delivery_authority".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("job"),
                    effect_variant: ev_id("TerminalCommitted"),
                    to_machine: mi_id("runtime_delivery"),
                    input_variant: rv(RouteTargetKind::Input, "CommitDelivery"),
                },
                statement: "job terminal outbox entries enter generated runtime delivery authority before any acknowledgement".into(),
                references_machines: vec![mi_id("job"), mi_id("runtime_delivery")],
                references_actors: vec![
                    act_id("job_authority"),
                    act_id("runtime_delivery_authority"),
                ],
            },
            CompositionInvariant {
                name: "job_notification_reaches_runtime_delivery_authority".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("job"),
                    effect_variant: ev_id("NotificationCommitted"),
                    to_machine: mi_id("runtime_delivery"),
                    input_variant: rv(RouteTargetKind::Input, "CommitDelivery"),
                },
                statement: "job notification outbox entries enter generated runtime delivery authority before any acknowledgement".into(),
                references_machines: vec![mi_id("job"), mi_id("runtime_delivery")],
                references_actors: vec![
                    act_id("job_authority"),
                    act_id("runtime_delivery_authority"),
                ],
            },
            CompositionInvariant {
                name: "runtime_commit_ack_is_the_job_delivery_ack_source".into(),
                kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                    route_name: route_id(
                        "runtime_delivery_commit_acknowledges_job_outbox",
                    ),
                    to_machine: mi_id("job"),
                    input_variant: rv(RouteTargetKind::Input, "MarkDeliveryApplied"),
                    from_machine: mi_id("runtime_delivery"),
                    effect_variant: ev_id("DeliveryCommitted"),
                },
                statement: "a fresh job outbox acknowledgement originates from the generated runtime delivery commit effect".into(),
                references_machines: vec![mi_id("job"), mi_id("runtime_delivery")],
                references_actors: vec![
                    act_id("job_authority"),
                    act_id("runtime_delivery_authority"),
                ],
            },
            CompositionInvariant {
                name: "runtime_reuse_ack_is_the_retry_ack_source".into(),
                kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                    route_name: route_id(
                        "runtime_delivery_reuse_acknowledges_job_outbox",
                    ),
                    to_machine: mi_id("job"),
                    input_variant: rv(RouteTargetKind::Input, "MarkDeliveryApplied"),
                    from_machine: mi_id("runtime_delivery"),
                    effect_variant: ev_id("DeliveryReused"),
                },
                statement: "a replayed projector acknowledgement originates from exact generated runtime delivery reuse".into(),
                references_machines: vec![mi_id("job"), mi_id("runtime_delivery")],
                references_actors: vec![
                    act_id("job_authority"),
                    act_id("runtime_delivery_authority"),
                ],
            },
        ],
        witnesses: vec![
            runtime_delivery_first_commit_witness(),
            runtime_delivery_notification_commit_witness(),
            runtime_delivery_crash_retry_reuse_witness(),
            runtime_delivery_out_of_order_acknowledgement_witness(),
            runtime_delivery_apply_after_ahead_acknowledgement_witness(),
            runtime_delivery_status_classification_witness(),
            runtime_delivery_refused_then_applied_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

pub fn schedule_runtime_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("schedule_runtime_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("occurrence"),
                machine_name: mach_id("OccurrenceLifecycleMachine"),
                actor: act_id("occurrence_authority"),
            },
            // Bind the schedule authority so
            // `OccurrenceLifecycleMachine::OccurrencesSuperseded` has a
            // declared consumer in this composition. Runtime-delivery
            // compositions still own the claim→delivery seam, but the
            // machine-level `=> routed [ScheduleLifecycleMachine]`
            // disposition is unconditional: if OccurrencesSuperseded
            // fires from this bundle's occurrence authority, it must
            // have somewhere to land. Mirrors `schedule_bundle`'s
            // `occurrence_supersede_ack_returns_to_schedule` route.
            MachineInstance {
                instance_id: mi_id("schedule"),
                machine_name: mach_id("ScheduleLifecycleMachine"),
                actor: act_id("schedule_authority"),
            },
        ],
        actors: vec![
            machine_actor("occurrence_authority"),
            machine_actor("schedule_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            // Outbound: schedule revisions supersede pending occurrences.
            // Mirrors `schedule_bundle::revision_supersede_enters_occurrence_authority`.
            // The runtime bundle rarely originates schedule edits, but
            // binding ScheduleLifecycleMachine here means its routed
            // effects must have declared consumers; the reverse ack
            // route below closes the pair.
            route(
                "revision_supersede_enters_occurrence_authority",
                "schedule",
                "SupersedePendingOccurrences",
                "occurrence",
                RouteTargetKind::Input,
                "Supersede",
                &[
                    bind("superseded_by_revision", "superseding_revision"),
                    bind("at_utc_ms", "at_utc_ms"),
                ],
            ),
            route(
                "occurrence_supersede_ack_returns_to_schedule",
                "occurrence",
                "OccurrencesSuperseded",
                "schedule",
                RouteTargetKind::Input,
                "ConfirmOccurrencesSuperseded",
                &[
                    bind("occurrence_id", "occurrence_id"),
                    bind("superseding_revision", "superseding_revision"),
                ],
            ),
        ],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![transaction_plan(
            "transactional_runtime_claim",
            "claim_and_runtime_handoff",
            "transactional claim establishes the durable lease before runtime delivery begins",
            "ScheduleStore::claim_due_occurrences",
            &[],
        )],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![],
        witnesses: vec![
            revision_supersede_route_witness(),
            occurrence_supersede_ack_route_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

pub fn schedule_mob_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("schedule_mob_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("occurrence"),
                machine_name: mach_id("OccurrenceLifecycleMachine"),
                actor: act_id("occurrence_authority"),
            },
            // Bind the schedule authority so
            // `OccurrenceLifecycleMachine::OccurrencesSuperseded` has a
            // declared consumer in this composition. Mob-delivery
            // compositions still own the claim→delivery seam, but the
            // machine-level `=> routed [ScheduleLifecycleMachine]`
            // disposition is unconditional: if OccurrencesSuperseded
            // fires from this bundle's occurrence authority, it must
            // have somewhere to land. Mirrors `schedule_bundle` and
            // `schedule_runtime_bundle`.
            MachineInstance {
                instance_id: mi_id("schedule"),
                machine_name: mach_id("ScheduleLifecycleMachine"),
                actor: act_id("schedule_authority"),
            },
        ],
        actors: vec![
            machine_actor("occurrence_authority"),
            machine_actor("schedule_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            // Outbound: schedule revisions supersede pending occurrences.
            // Mirrors `schedule_bundle::revision_supersede_enters_occurrence_authority`.
            // The mob bundle rarely originates schedule edits, but
            // binding ScheduleLifecycleMachine here means its routed
            // effects must have declared consumers; the reverse ack
            // route below closes the pair.
            route(
                "revision_supersede_enters_occurrence_authority",
                "schedule",
                "SupersedePendingOccurrences",
                "occurrence",
                RouteTargetKind::Input,
                "Supersede",
                &[
                    bind("superseded_by_revision", "superseding_revision"),
                    bind("at_utc_ms", "at_utc_ms"),
                ],
            ),
            route(
                "occurrence_supersede_ack_returns_to_schedule",
                "occurrence",
                "OccurrencesSuperseded",
                "schedule",
                RouteTargetKind::Input,
                "ConfirmOccurrencesSuperseded",
                &[
                    bind("occurrence_id", "occurrence_id"),
                    bind("superseding_revision", "superseding_revision"),
                ],
            ),
        ],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![transaction_plan(
            "transactional_mob_claim",
            "claim_and_mob_handoff",
            "transactional claim establishes the durable lease before mob delivery begins",
            "ScheduleStore::claim_due_occurrences",
            &[],
        )],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![],
        witnesses: vec![
            revision_supersede_route_witness(),
            occurrence_supersede_ack_route_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

pub fn meerkat_mob_seam_composition() -> CompositionSchema {
    let mut handoff_protocols = Vec::new();
    handoff_protocols.extend(mob_bundle_composition().handoff_protocols);
    handoff_protocols.extend(external_tool_bundle_composition().handoff_protocols);
    handoff_protocols.extend(comms_trust_bundle_composition().handoff_protocols);
    handoff_protocols.extend(supervisor_trust_bundle_composition().handoff_protocols);
    handoff_protocols.extend(mob_destroy_session_ingress_bundle_composition().handoff_protocols);

    CompositionSchema {
        name: comp_id("meerkat_mob_seam"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("meerkat"),
                machine_name: mach_id("MeerkatMachine"),
                actor: act_id("meerkat_kernel"),
            },
            MachineInstance {
                instance_id: mi_id("mob"),
                machine_name: mach_id("MobMachine"),
                actor: act_id("mob_kernel"),
            },
        ],
        actors: vec![
            machine_actor("meerkat_kernel"),
            machine_actor("mob_kernel"),
            owner_actor("ops_lifecycle_owner"),
            owner_actor("surface_host_owner"),
            owner_actor("comms_trust_reconcile_owner"),
            owner_actor("mob_comms_trust_owner"),
            owner_actor("supervisor_bridge_owner"),
            owner_actor("mob_destroy_session_ingress_owner"),
        ],
        handoff_protocols,
        entry_inputs: vec![
            EntryInput {
                name: entry_input_id("spawn_member"),
                machine: mi_id("mob"),
                // Spawn is now a machine-driven sub-lifecycle: `BeginSpawnExec`
                // opens the per-identity window (the shell then executes each
                // obligation step and `CommitSpawnMembership`/`CommitSpawnActivation`
                // commit the guarded phases). The external entry is the opener.
                input_variant: iv_id("BeginSpawnExec"),
            },
            EntryInput {
                name: entry_input_id("submit_work"),
                machine: mi_id("mob"),
                input_variant: iv_id("SubmitWork"),
            },
            EntryInput {
                name: entry_input_id("retire_member"),
                machine: mi_id("mob"),
                input_variant: iv_id("Retire"),
            },
            EntryInput {
                name: entry_input_id("destroy_mob"),
                machine: mi_id("mob"),
                input_variant: iv_id("Destroy"),
            },
            // GPT Live uses the existing mob/runtime seam. These entry points
            // admit provider-neutral observations into MeerkatMachine; worker
            // placement and execution remain MobMachine-owned through the
            // existing spawn/submit/retire routes above.
            EntryInput {
                name: entry_input_id("bind_live_execution_channel"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("BindLiveExecutionChannel"),
            },
            EntryInput {
                name: entry_input_id("stage_experimental_live_execution"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("StageExperimentalLiveExecution"),
            },
            EntryInput {
                name: entry_input_id("observe_live_provider_turn_started"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ObserveLiveProviderTurnStarted"),
            },
            EntryInput {
                name: entry_input_id("observe_live_assistant_turn_started"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ObserveLiveAssistantTurnStarted"),
            },
            EntryInput {
                name: entry_input_id("advance_live_assistant_playback_segment"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AdvanceLiveAssistantPlaybackSegment"),
            },
            EntryInput {
                name: entry_input_id("admit_live_interaction"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AdmitLiveInteraction"),
            },
            EntryInput {
                name: entry_input_id("admit_live_delegation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AdmitLiveDelegation"),
            },
            EntryInput {
                name: entry_input_id("admit_live_interaction_delegation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AdmitLiveInteractionDelegation"),
            },
            EntryInput {
                name: entry_input_id("reconcile_live_delegation_transcript"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ReconcileLiveDelegationTranscript"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_worker_start"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationWorkerStart"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_delegation_worker_start"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveDelegationWorkerStart"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_transcript_cancellation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationTranscriptTerminalCancellation"),
            },
            EntryInput {
                name: entry_input_id("supersede_live_interaction"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("SupersedeLiveInteraction"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_delegation_cancellation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveDelegationCancellation"),
            },
            EntryInput {
                name: entry_input_id("record_live_delegation_worker_terminal"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("RecordLiveDelegationWorkerTerminal"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_worker_retirement"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationWorkerRetirement"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_delegation_worker_retirement"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveDelegationWorkerRetirement"),
            },
            EntryInput {
                name: entry_input_id("abandon_live_interaction"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AbandonLiveInteraction"),
            },
            EntryInput {
                name: entry_input_id("requeue_live_delegation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("RequeueLiveDelegation"),
            },
            EntryInput {
                name: entry_input_id("cancel_queued_live_delegation"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("CancelQueuedLiveDelegation"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_narration"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationNarration"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_steer"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationSteer"),
            },
            EntryInput {
                name: entry_input_id("reconcile_live_delegation_steer"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ReconcileLiveDelegationSteer"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_delegation_steer_delivery"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveDelegationSteerDelivery"),
            },
            EntryInput {
                name: entry_input_id("complete_live_interaction"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("CompleteLiveInteraction"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_consequential_effect"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveConsequentialEffect"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_result_release"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationResultRelease"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_delegation_result_delivery"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveDelegationResultDelivery"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_delegation_result_delivery"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveDelegationResultDelivery"),
            },
            EntryInput {
                name: entry_input_id("bind_live_delegation_result_recovery_channel"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("BindLiveDelegationResultRecoveryChannel"),
            },
            EntryInput {
                name: entry_input_id("enqueue_live_context_row"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("EnqueueLiveContextRow"),
            },
            EntryInput {
                name: entry_input_id("advance_live_context_canonical_coverage"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AdvanceLiveContextCanonicalCoverage"),
            },
            EntryInput {
                name: entry_input_id("authorize_live_context_append"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("AuthorizeLiveContextAppend"),
            },
            EntryInput {
                name: entry_input_id("resolve_live_context_append"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("ResolveLiveContextAppend"),
            },
            EntryInput {
                name: entry_input_id("bind_live_context_recovery_channel"),
                machine: mi_id("meerkat"),
                input_variant: iv_id("BindLiveContextRecoveryChannel"),
            },
        ],
        routes: vec![
            // The composition's routed placement owns a mob member's
            // residency: it marks the registration Composition-owned, so an
            // empty resume keeps the member serving (a mob member, once
            // loaded, stays loaded until its mob releases it).
            route(
                "binding_request_reaches_meerkat",
                "mob",
                "RequestRuntimeBinding",
                "meerkat",
                RouteTargetKind::Input,
                "PrepareBindings",
                &[
                    bind("agent_runtime_id", "agent_runtime_id"),
                    bind("fence_token", "fence_token"),
                    bind("generation", "generation"),
                    bind("session_id", "session_id"),
                    RouteFieldBinding {
                        to_field: fld_id("residency_owner"),
                        source: RouteBindingSource::Literal(named_variant(
                            "SessionResidencyOwner",
                            "Composition",
                        )),
                    },
                ],
            ),
            route(
                "work_request_reaches_meerkat",
                "mob",
                "RequestRuntimeIngress",
                "meerkat",
                RouteTargetKind::Input,
                "Ingest",
                &[
                    bind("runtime_id", "agent_runtime_id"),
                    bind("fence_token", "fence_token"),
                    bind("generation", "generation"),
                    bind("session_id", "session_id"),
                    bind("work_id", "work_id"),
                    bind("origin", "origin"),
                ],
            ),
            route(
                "retire_request_reaches_meerkat",
                "mob",
                "RequestRuntimeRetire",
                "meerkat",
                RouteTargetKind::Input,
                "Retire",
                &[bind("session_id", "session_id")],
            ),
            // Typed C-F3 declaration: this is a request-side teardown route.
            // The named `detach_obligation` protocol must declare
            // `TeardownObligationClass::DetachBeforeDestroy` and ack the
            // session-ingress detach before the destroy request is routed.
            Route {
                teardown: Some(EffectTeardownClass::DestroyRequest {
                    detach_obligation: protocol_id("mob_destroying_session_ingress"),
                }),
                ..route(
                    "destroy_request_reaches_meerkat",
                    "mob",
                    "RequestRuntimeDestroy",
                    "meerkat",
                    RouteTargetKind::Input,
                    "Destroy",
                    &[bind("session_id", "session_id")],
                )
            },
            // The bound registration's epoch reaches the mob with the binding
            // so that a later release is honoured only for that epoch.
            route(
                "runtime_bound_reaches_mob",
                "meerkat",
                "RuntimeBound",
                "mob",
                RouteTargetKind::Signal,
                "ObserveRuntimeReady",
                &[
                    bind("agent_runtime_id", "agent_runtime_id"),
                    bind("fence_token", "fence_token"),
                    bind("runtime_epoch_id", "runtime_epoch_id"),
                ],
            ),
            // Every released registration (each UnregisterSession arm)
            // reaches the owning mob, which demotes exactly that Live
            // materialization to Dormant. A stale release is an accepted no-op
            // on the mob side. A mob member's empty resume never unregisters
            // (its registration is Composition-owned), so it releases nothing.
            Route {
                name: route_id("runtime_registration_released_reaches_mob"),
                from_machine: mi_id("meerkat"),
                effect_variant: ev_id("RuntimeRegistrationReleased"),
                to: RouteTarget::new(
                    mi_id("mob"),
                    rv(RouteTargetKind::Signal, "ReleaseMemberMaterialization"),
                ),
                bindings: vec![
                    bind("agent_runtime_id", "agent_runtime_id"),
                    bind("fence_token", "fence_token"),
                    bind("runtime_epoch_id", "runtime_epoch_id"),
                    RouteFieldBinding {
                        to_field: fld_id("cause"),
                        source: RouteBindingSource::Literal(named_variant(
                            "MemberMaterializationLossCause",
                            "RegistrationReleased",
                        )),
                    },
                ],
                delivery: RouteDelivery::Immediate,
                teardown: None,
            },
            route(
                "runtime_retired_reaches_mob",
                "meerkat",
                "RuntimeRetired",
                "mob",
                RouteTargetKind::Signal,
                "ObserveRuntimeRetired",
                &[
                    bind("agent_runtime_id", "agent_runtime_id"),
                    bind("fence_token", "fence_token"),
                ],
            ),
            // Reply-signal teardown observation: the destroy already
            // happened by the time this fires, so no paired detach
            // obligation is required — declared typed instead of being
            // excluded by a `starts_with("Request")` name filter.
            Route {
                teardown: Some(EffectTeardownClass::TeardownObservation),
                ..route(
                    "runtime_destroyed_reaches_mob",
                    "meerkat",
                    "RuntimeDestroyed",
                    "mob",
                    RouteTargetKind::Signal,
                    "ObserveRuntimeDestroyed",
                    &[
                        bind("agent_runtime_id", "agent_runtime_id"),
                        bind("fence_token", "fence_token"),
                    ],
                )
            },
        ],
        route_target_selectors: vec![],
        // Wave-c C-6p: the mob→meerkat seam now declares a typed composition
        // driver. Its sole role is to opt the composition into codegen
        // emission — `render_composition_driver` gates on `driver: Some(...)`
        // and generates the `MeerkatMobSeamEffect` enum + `route_to_input`
        // function that the runtime dispatcher (B-5
        // `CatalogCompositionDispatcher`) consumes. The four `watched_effects`
        // and `dispatch_routes` below mirror the four Input-kind `routes`
        // above (producer=mob, consumer=meerkat); Signal-kind routes are
        // emitted through the generated `route_to_signal` surface.
        driver: Some(CompositionDriver {
            name: driver_id("meerkat_mob_seam_driver"),
            rust: CompositionDriverRustBinding {
                module_path: "crates/meerkat-runtime/src/generated/meerkat_mob_seam.rs".into(),
                driver_type: "MeerkatMobSeamDriver".into(),
                store_plan_type: "MeerkatMobSeamStorePlan".into(),
                work_type: "MeerkatMobSeamWork".into(),
                decision_type: "MeerkatMobSeamDecision".into(),
                required_imports: vec![],
            },
            watched_effects: vec![
                WatchedEffect {
                    producer_instance: mi_id("mob"),
                    effect_variant: ev_id("RequestRuntimeBinding"),
                },
                WatchedEffect {
                    producer_instance: mi_id("mob"),
                    effect_variant: ev_id("RequestRuntimeIngress"),
                },
                WatchedEffect {
                    producer_instance: mi_id("mob"),
                    effect_variant: ev_id("RequestRuntimeRetire"),
                },
                WatchedEffect {
                    producer_instance: mi_id("mob"),
                    effect_variant: ev_id("RequestRuntimeDestroy"),
                },
            ],
            dispatch_routes: vec![
                DriverDispatchRoute {
                    name: route_id("binding_request_reaches_meerkat"),
                    target_instance: mi_id("meerkat"),
                    target_kind: RouteTargetKind::Input,
                    input_variant: RouteVariantId::Input(iv_id("PrepareBindings")),
                },
                DriverDispatchRoute {
                    name: route_id("work_request_reaches_meerkat"),
                    target_instance: mi_id("meerkat"),
                    target_kind: RouteTargetKind::Input,
                    input_variant: RouteVariantId::Input(iv_id("Ingest")),
                },
                DriverDispatchRoute {
                    name: route_id("retire_request_reaches_meerkat"),
                    target_instance: mi_id("meerkat"),
                    target_kind: RouteTargetKind::Input,
                    input_variant: RouteVariantId::Input(iv_id("Retire")),
                },
                DriverDispatchRoute {
                    name: route_id("destroy_request_reaches_meerkat"),
                    target_instance: mi_id("meerkat"),
                    target_kind: RouteTargetKind::Input,
                    input_variant: RouteVariantId::Input(iv_id("Destroy")),
                },
            ],
            refusal_closures: vec![
                DriverRefusalClosure {
                    dispatch_route: route_id("binding_request_reaches_meerkat"),
                    feedback_instance: mi_id("mob"),
                    feedback_input: iv_id("ResolveRuntimeBindingRefusal"),
                    field_bindings: vec![
                        refusal_effect_bind("agent_identity", "agent_identity"),
                        refusal_effect_bind("agent_runtime_id", "agent_runtime_id"),
                        refusal_effect_bind("session_id", "session_id"),
                        refusal_code_bind("refusal_code"),
                        refusal_message_bind("reason"),
                        // The wake attempt the refused request belongs to, so
                        // a late refusal is fenced like every wake feedback.
                        refusal_effect_bind("attempt", "attempt"),
                    ],
                },
                DriverRefusalClosure {
                    dispatch_route: route_id("work_request_reaches_meerkat"),
                    feedback_instance: mi_id("mob"),
                    feedback_input: iv_id("ResolveRuntimeIngressRefusal"),
                    field_bindings: vec![
                        refusal_effect_bind("agent_runtime_id", "agent_runtime_id"),
                        refusal_effect_bind("fence_token", "fence_token"),
                        refusal_effect_bind("session_id", "session_id"),
                        refusal_effect_bind("work_id", "work_id"),
                        refusal_effect_bind("origin", "origin"),
                        refusal_code_bind("refusal_code"),
                        refusal_message_bind("reason"),
                    ],
                },
                DriverRefusalClosure {
                    dispatch_route: route_id("retire_request_reaches_meerkat"),
                    feedback_instance: mi_id("mob"),
                    feedback_input: iv_id("ResolveRuntimeRetireRefusal"),
                    field_bindings: vec![
                        refusal_effect_bind("agent_identity", "agent_identity"),
                        refusal_effect_bind("agent_runtime_id", "agent_runtime_id"),
                        refusal_effect_bind("session_id", "session_id"),
                        refusal_code_bind("refusal_code"),
                        refusal_message_bind("reason"),
                    ],
                },
            ],
        }),
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![],
        witnesses: vec![
            basic_round_trip_witness(),
            retire_runtime_path_witness(),
            destroy_runtime_path_witness(),
            stop_holds_and_resume_releases_member_run_starts_witness(),
            retire_at_scope_current_then_retire_witness(),
            retire_at_scope_no_current_incarnation_witness(),
            retire_at_scope_stale_fence_token_witness(),
            retire_at_scope_stale_session_binding_witness(),
            retire_at_scope_mob_not_running_witness(),
            registration_release_leaves_member_dormant_witness(),
            empty_resume_keeps_member_live_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

pub fn workgraph_attention_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("workgraph_attention_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("workgraph"),
                machine_name: mach_id("WorkGraphLifecycleMachine"),
                actor: act_id("workgraph_authority"),
            },
            MachineInstance {
                instance_id: mi_id("attention"),
                machine_name: mach_id("WorkAttentionLifecycleMachine"),
                actor: act_id("attention_authority"),
            },
            MachineInstance {
                instance_id: mi_id("admission"),
                machine_name: mach_id("WorkItemAdmissionMachine"),
                actor: act_id("admission_authority"),
            },
        ],
        actors: vec![
            machine_actor("workgraph_authority"),
            machine_actor("attention_authority"),
            machine_actor("admission_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            Route {
                name: route_id("work_item_create_binds_admission"),
                from_machine: mi_id("workgraph"),
                effect_variant: ev_id("Created"),
                to: RouteTarget::new(mi_id("admission"), rv(RouteTargetKind::Input, "Bind")),
                bindings: vec![
                    bind("admission_key", "admission_key"),
                    bind("request_digest", "admission_request_digest"),
                ],
                delivery: RouteDelivery::Immediate,
                teardown: None,
            },
            Route {
            name: route_id("work_item_close_stops_attention"),
            from_machine: mi_id("workgraph"),
            effect_variant: ev_id("Closed"),
            to: RouteTarget::new(
                mi_id("attention"),
                rv(RouteTargetKind::Input, "Stop"),
            ),
            bindings: vec![
                bind("at_utc_ms", "at_utc_ms"),
                owner_bind("expected_revision"),
            ],
            delivery: RouteDelivery::Immediate,
            teardown: None,
        }],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![
            transaction_plan(
                "transactional_create_binds_admission",
                "create_work_item",
                "a work item create and its admission identity commit together: the item row, its Created event and (for a keyed create) the realm/namespace key index are written in one store transaction, so no item exists without its identity and no identity without its item",
                "WorkGraphStore::insert_item_admitted",
                &["work_item_create_binds_admission"],
            ),
            transaction_plan(
            "transactional_close_stops_attention",
            "close_work_item",
            "terminal work item close atomically stops one co-resident live attention binding; production fan-out applies this transaction per binding",
            "WorkGraphStore::update_item_and_attention_cas",
            &["work_item_close_stops_attention"],
        )],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "work_item_create_routes_to_admission_bind".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("workgraph"),
                    effect_variant: ev_id("Created"),
                    to_machine: mi_id("admission"),
                    input_variant: rv(RouteTargetKind::Input, "Bind"),
                },
                statement: "structural: the work item Created effect is routed to the admission Bind input for that create's identity. This is not a delivery or atomicity proof; \"no keyed item without its Admitted identity\" rests on Immediate delivery plus the single-transaction WorkGraphStore::insert_item_admitted (transactional_create_binds_admission) and its crash-between-writes test".into(),
                references_machines: vec![mi_id("workgraph"), mi_id("admission")],
                references_actors: vec![act_id("workgraph_authority"), act_id("admission_authority")],
            },
            CompositionInvariant {
                name: "admission_bind_originates_from_work_item_create".into(),
                kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                    route_name: route_id("work_item_create_binds_admission"),
                    to_machine: mi_id("admission"),
                    input_variant: rv(RouteTargetKind::Input, "Bind"),
                    from_machine: mi_id("workgraph"),
                    effect_variant: ev_id("Created"),
                },
                statement: "observed provenance: every admission Bind observed in a run originates from a work item Created effect over work_item_create_binds_admission, so the model admits no orphan admission; durable atomicity is the store transaction's job, not this check's".into(),
                references_machines: vec![mi_id("workgraph"), mi_id("admission")],
                references_actors: vec![act_id("workgraph_authority"), act_id("admission_authority")],
            },
            CompositionInvariant {
                name: "closed_work_item_routes_to_attention_stop".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("workgraph"),
                    effect_variant: ev_id("Closed"),
                    to_machine: mi_id("attention"),
                    input_variant: rv(RouteTargetKind::Input, "Stop"),
                },
                statement: "terminal WorkGraph item closure stops co-resident attention bindings through the canonical WorkGraph-to-attention route".into(),
                references_machines: vec![mi_id("workgraph"), mi_id("attention")],
                references_actors: vec![act_id("workgraph_authority"), act_id("attention_authority")],
            },
            CompositionInvariant {
                name: "attention_stop_originates_from_work_item_close".into(),
                kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                    route_name: route_id("work_item_close_stops_attention"),
                    to_machine: mi_id("attention"),
                    input_variant: rv(RouteTargetKind::Input, "Stop"),
                    from_machine: mi_id("workgraph"),
                    effect_variant: ev_id("Closed"),
                },
                statement: "attention stop on terminal item closure is not ad hoc service-only mutation; it originates from the WorkGraph Closed effect route".into(),
                references_machines: vec![mi_id("workgraph"), mi_id("attention")],
                references_actors: vec![act_id("workgraph_authority"), act_id("attention_authority")],
            },
        ],
        witnesses: vec![CompositionWitness {
            name: witness_id("close_stops_attention_route"),
            preload_inputs: vec![
                workgraph_create_open_witness_input(Expr::None, Expr::None),
                witness_input(
                    "workgraph",
                    "CloseCompleted",
                    vec![
                        witness_field("expected_revision", Expr::U64(1)),
                        witness_field("at_utc_ms", Expr::U64(1)),
                    ],
                ),
            ],
            expected_routes: vec![
                route_id("work_item_create_binds_admission"),
                route_id("work_item_close_stops_attention"),
            ],
            expected_scheduler_rules: vec![],
            expected_states: vec![],
            expected_transitions: vec![
                witness_transition("workgraph", "CreateOpen"),
                witness_transition("admission", "BindUnkeyed"),
                witness_transition("workgraph", "CloseOpenCompleted"),
                witness_transition("attention", "StopActive"),
            ],
            expected_transition_order: vec![CompositionWitnessTransitionOrder {
                earlier: witness_transition("workgraph", "CloseOpenCompleted"),
                later: witness_transition("attention", "StopActive"),
            }],
            state_limits: CompositionStateLimits {
                step_limit: 8,
                pending_input_limit: 8,
                pending_route_limit: 8,
                delivered_route_limit: 1,
                emitted_effect_limit: 3,
                seq_limit: 0,
                set_limit: 0,
                map_limit: 0,
            },
        },
        workgraph_keyed_admission_replay_witness(),
        workgraph_unkeyed_admission_replay_witness(),
        workgraph_unpaired_admission_rejected_witness(
            "unpaired_create_open_admission_rejected",
            "CreateOpen",
            workgraph_create_witness_input(
                "CreateOpen",
                some_string("workadmissionkeyref_1"),
                Expr::None,
            ),
            true,
        ),
        workgraph_unpaired_admission_rejected_witness(
            "unpaired_create_blocked_admission_rejected",
            "CreateBlocked",
            workgraph_create_witness_input(
                "CreateBlocked",
                Expr::None,
                some_string("workadmissiondigestref_1"),
            ),
            false,
        )],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

fn workgraph_create_open_witness_input(
    admission_key: Expr,
    admission_request_digest: Expr,
) -> CompositionWitnessInput {
    workgraph_create_witness_input("CreateOpen", admission_key, admission_request_digest)
}

fn workgraph_create_witness_input(
    input: &str,
    admission_key: Expr,
    admission_request_digest: Expr,
) -> CompositionWitnessInput {
    witness_input(
        "workgraph",
        input,
        vec![
            witness_field("due_at_utc_ms", Expr::None),
            witness_field("not_before_utc_ms", Expr::None),
            witness_field("snoozed_until_utc_ms", Expr::None),
            witness_field(
                "completion_policy",
                named_variant("WorkCompletionPolicy", "SelfAttest"),
            ),
            witness_field("completion_supervisor_owner_key", Expr::None),
            witness_field("completion_reviewer_quorum_threshold", Expr::None),
            witness_field(
                "failed_child_join_policy",
                named_variant("FailedChildJoinPolicy", "RequireSuccess"),
            ),
            witness_field(
                "cancelled_child_join_policy",
                named_variant("CancelledChildJoinPolicy", "RequireSuccess"),
            ),
            witness_field("unresolved_blocker_count", Expr::U64(0)),
            witness_field("admission_key", admission_key),
            witness_field("admission_request_digest", admission_request_digest),
        ],
    )
}

fn workgraph_classify_admission_witness_input(key: Expr, digest: Expr) -> CompositionWitnessInput {
    witness_input(
        "admission",
        "ClassifyAdmissionReplay",
        vec![
            witness_field("requested_admission_key", key),
            witness_field("requested_request_digest", digest),
        ],
    )
}

fn workgraph_admission_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 8,
        pending_input_limit: 8,
        pending_route_limit: 2,
        delivered_route_limit: 1,
        emitted_effect_limit: 6,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

/// A keyed item replays exactly under its own key and digest, conflicts under
/// its key with another digest, and is a key mismatch under another key. Each
/// expectation holds on every behavior that completes the script, so a guard
/// that lets one request take a second classification arm fails the witness.
fn workgraph_keyed_admission_replay_witness() -> CompositionWitness {
    let key = "workadmissionkeyref_1";
    let digest = "workadmissiondigestref_1";
    CompositionWitness {
        name: witness_id("keyed_admission_replay_classification"),
        preload_inputs: vec![
            workgraph_create_open_witness_input(some_string(key), some_string(digest)),
            workgraph_classify_admission_witness_input(plain_string(key), plain_string(digest)),
            workgraph_classify_admission_witness_input(
                plain_string(key),
                plain_string("workadmissiondigestref_2"),
            ),
            workgraph_classify_admission_witness_input(
                plain_string("workadmissionkeyref_2"),
                plain_string(digest),
            ),
        ],
        expected_routes: vec![route_id("work_item_create_binds_admission")],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("workgraph", "CreateOpen"),
            witness_transition("admission", "BindKeyed"),
            witness_transition("admission", "ClassifyAdmissionReplayExactAdmitted"),
            witness_transition("admission", "ClassifyAdmissionReplayConflictAdmitted"),
            witness_transition("admission", "ClassifyAdmissionReplayKeyMismatchAdmitted"),
        ],
        expected_transition_order: vec![
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("workgraph", "CreateOpen"),
                later: witness_transition("admission", "BindKeyed"),
            },
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("admission", "BindKeyed"),
                later: witness_transition("admission", "ClassifyAdmissionReplayExactAdmitted"),
            },
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("admission", "ClassifyAdmissionReplayExactAdmitted"),
                later: witness_transition("admission", "ClassifyAdmissionReplayConflictAdmitted"),
            },
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("admission", "ClassifyAdmissionReplayConflictAdmitted"),
                later: witness_transition(
                    "admission",
                    "ClassifyAdmissionReplayKeyMismatchAdmitted",
                ),
            },
        ],
        state_limits: workgraph_admission_witness_limits(),
    }
}

/// An item created without admission identity is a key mismatch for any
/// keyed request: an unkeyed create never replays or conflicts.
fn workgraph_unkeyed_admission_replay_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("unkeyed_admission_replay_is_key_mismatch"),
        preload_inputs: vec![
            workgraph_create_open_witness_input(Expr::None, Expr::None),
            workgraph_classify_admission_witness_input(
                plain_string("workadmissionkeyref_1"),
                plain_string("workadmissiondigestref_1"),
            ),
        ],
        expected_routes: vec![route_id("work_item_create_binds_admission")],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("workgraph", "CreateOpen"),
            witness_transition("admission", "BindUnkeyed"),
            witness_transition("admission", "ClassifyAdmissionReplayKeyMismatchUnkeyed"),
        ],
        expected_transition_order: vec![
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("workgraph", "CreateOpen"),
                later: witness_transition("admission", "BindUnkeyed"),
            },
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("admission", "BindUnkeyed"),
                later: witness_transition("admission", "ClassifyAdmissionReplayKeyMismatchUnkeyed"),
            },
        ],
        state_limits: workgraph_admission_witness_limits(),
    }
}

/// A half-present admission identity is refused on a create input, and the
/// item stays creatable through that same input. A witness only admits its
/// expected transitions, so each create input gets its own script ending in
/// a successful create of that kind: dropping the paired guard on that input
/// lets its create arm take the half-present request, the rejection goes
/// unobserved, and the witness cannot complete.
fn workgraph_unpaired_admission_rejected_witness(
    name: &str,
    create_input: &str,
    half_present: CompositionWitnessInput,
    classify_first: bool,
) -> CompositionWitness {
    let order = |earlier: (&str, &str), later: (&str, &str)| CompositionWitnessTransitionOrder {
        earlier: witness_transition(earlier.0, earlier.1),
        later: witness_transition(later.0, later.1),
    };
    let rejected_name = format!("{create_input}RejectedUnpairedAdmission");
    let classify_absent = ("admission", "ClassifyAdmissionReplayKeyMismatchAbsent");
    let rejected = ("workgraph", rejected_name.as_str());
    let create = ("workgraph", create_input);
    let bind = ("admission", "BindUnkeyed");
    let mut preload_inputs = Vec::new();
    let mut steps = Vec::new();
    if classify_first {
        // Nothing is bound yet: a classify is a key mismatch in Absent.
        preload_inputs.push(workgraph_classify_admission_witness_input(
            plain_string("workadmissionkeyref_1"),
            plain_string("workadmissiondigestref_1"),
        ));
        steps.push(classify_absent);
    }
    preload_inputs.push(half_present);
    preload_inputs.push(workgraph_create_witness_input(
        create_input,
        Expr::None,
        Expr::None,
    ));
    steps.extend([rejected, create, bind]);
    CompositionWitness {
        name: witness_id(name),
        preload_inputs,
        expected_routes: vec![route_id("work_item_create_binds_admission")],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: steps
            .iter()
            .map(|(machine, transition)| witness_transition(machine, transition))
            .collect(),
        expected_transition_order: steps
            .windows(2)
            .map(|pair| order(pair[0], pair[1]))
            .collect(),
        state_limits: CompositionStateLimits {
            step_limit: 16,
            pending_input_limit: 8,
            pending_route_limit: 2,
            delivered_route_limit: 1,
            emitted_effect_limit: 8,
            seq_limit: 0,
            set_limit: 0,
            map_limit: 0,
        },
    }
}

pub fn workgraph_flow_bundle_composition() -> CompositionSchema {
    let feedback = |input: &str, fields: Vec<FeedbackFieldBinding>| FeedbackInputRef {
        machine_instance: mi_id("work_execution"),
        input_variant: iv_id(input),
        field_bindings: fields,
    };
    let owner_detail = |context: &str| FeedbackFieldBinding {
        input_field: fld_id("detail"),
        source: FeedbackFieldSource::OwnerContext(context.into()),
    };
    let protocol = |name: &str,
                    effect: &str,
                    fields: &[&str],
                    allowed_feedback_inputs: Vec<FeedbackInputRef>| {
        let mut required_imports = vec![
            "use crate::machines::work_execution_lifecycle::{WorkExecutionLifecycleEffect, WorkExecutionLifecycleInput, WorkExecutionLifecycleMachineAuthority, WorkExecutionLifecycleMachineMutator, WorkExecutionLifecycleMachineTransition, WorkExecutionLifecycleMachineTransitionError};".into(),
        ];
        if fields.contains(&"kind") {
            required_imports.push("use crate::WorkExecutionEvidenceKind;".into());
        }
        EffectHandoffProtocol {
        name: protocol_id(name),
        producer_instance: mi_id("work_execution"),
        effect_variant: ev_id(effect),
        realizing_actor: act_id("workgraph_flow_bridge_owner"),
        correlation_fields: vec![],
        obligation_fields: fields.iter().map(|field| fld_id(field)).collect(),
        allowed_feedback_inputs,
        closure_policy: ClosurePolicy::AckRequired,
        liveness_annotation: None,
        comms_trust_authority: None,
        durable_marker: None,
        teardown: None,
        rust: ProtocolRustBinding {
            module_path: format!(
                "crates/meerkat-workgraph/src/generated/protocol_{name}.rs"
            )
            .into(),
            generation_mode: ProtocolGenerationMode::EffectExtractor,
            required_imports,
            authority_type_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleMachineAuthority"
                    .into(),
            ),
            mutator_trait_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleMachineMutator"
                    .into(),
            ),
            input_enum_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleInput".into(),
            ),
            effect_enum_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleEffect".into(),
            ),
            transition_type_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleMachineTransition"
                    .into(),
            ),
            error_type_path: Some(
                "crate::machines::work_execution_lifecycle::WorkExecutionLifecycleMachineTransitionError"
                    .into(),
            ),
            executor_trigger_input_variant: None,
            bridge_source_type_path: None,
            helper_return_shape: ProtocolHelperReturnShape::Obligations,
            handle_trait_path: None,
            handle_feedback_bindings: vec![],
            input_payload_module_path: None,
            additional_modes: vec![],
        },
    }
    };

    CompositionSchema {
        name: comp_id("workgraph_flow_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("work_execution"),
            machine_name: mach_id("WorkExecutionLifecycleMachine"),
            actor: act_id("work_execution_authority"),
        }],
        actors: vec![
            machine_actor("work_execution_authority"),
            owner_actor("workgraph_flow_bridge_owner"),
        ],
        handoff_protocols: vec![
            protocol(
                "work_execution_flow_launch",
                "FlowLaunchRequested",
                &["binding_id", "run_id"],
                vec![
                    feedback("ConfirmFlowStarted", vec![]),
                    feedback("ObserveFlowRunning", vec![]),
                    feedback("ObserveFlowCompleted", vec![]),
                    feedback(
                        "ObserveFlowFailed",
                        vec![owner_detail("observed_failure_detail")],
                    ),
                    feedback(
                        "ObserveFlowCanceled",
                        vec![owner_detail("observed_cancellation_detail")],
                    ),
                    feedback(
                        "MarkLaunchUncertain",
                        vec![owner_detail("launch_uncertainty_detail")],
                    ),
                    feedback(
                        "QuarantineLaunch",
                        vec![owner_detail("launch_quarantine_detail")],
                    ),
                    feedback(
                        "ResolveLaunchFailed",
                        vec![owner_detail("launch_failure_detail")],
                    ),
                ],
            ),
            protocol(
                "work_execution_flow_observation",
                "FlowLaunchAccepted",
                &["binding_id", "run_id"],
                vec![
                    feedback("ObserveFlowRunning", vec![]),
                    feedback("ObserveFlowCompleted", vec![]),
                    feedback(
                        "ObserveFlowFailed",
                        vec![owner_detail("observed_failure_detail")],
                    ),
                    feedback(
                        "ObserveFlowCanceled",
                        vec![owner_detail("observed_cancellation_detail")],
                    ),
                    feedback("ObserveRunLost", vec![owner_detail("lost_run_detail")]),
                ],
            ),
            protocol(
                "work_execution_uncertain_launch_resolution",
                "FlowLaunchUncertain",
                &["binding_id", "run_id", "detail"],
                vec![
                    feedback("ConfirmFlowStarted", vec![]),
                    feedback("ObserveFlowRunning", vec![]),
                    feedback("ObserveFlowCompleted", vec![]),
                    feedback(
                        "ObserveFlowFailed",
                        vec![owner_detail("observed_failure_detail")],
                    ),
                    feedback(
                        "ObserveFlowCanceled",
                        vec![owner_detail("observed_cancellation_detail")],
                    ),
                    feedback(
                        "ResolveLaunchFailed",
                        vec![owner_detail("launch_failure_detail")],
                    ),
                    feedback(
                        "QuarantineLaunch",
                        vec![owner_detail("launch_quarantine_detail")],
                    ),
                ],
            ),
            protocol(
                "work_execution_quarantined_launch_resolution",
                "FlowLaunchQuarantined",
                &["binding_id", "run_id", "detail"],
                vec![
                    feedback("ConfirmFlowStarted", vec![]),
                    feedback("ObserveFlowRunning", vec![]),
                    feedback("ObserveFlowCompleted", vec![]),
                    feedback(
                        "ObserveFlowFailed",
                        vec![owner_detail("observed_failure_detail")],
                    ),
                    feedback(
                        "ObserveFlowCanceled",
                        vec![owner_detail("observed_cancellation_detail")],
                    ),
                ],
            ),
            protocol(
                "work_execution_success_evidence_projection",
                "EvidenceProjectionRequested",
                &["binding_id", "run_id", "kind"],
                vec![
                    feedback("ConfirmEvidenceProjected", vec![]),
                    feedback("ObserveRunLost", vec![owner_detail("lost_run_detail")]),
                ],
            ),
            protocol(
                "work_execution_failure_evidence_projection",
                "FlowFailureEvidenceProjectionRequested",
                &["binding_id", "run_id", "kind"],
                vec![feedback("ConfirmFlowFailureEvidenceProjected", vec![])],
            ),
            protocol(
                "work_execution_cancellation_evidence_projection",
                "FlowCancellationEvidenceProjectionRequested",
                &["binding_id", "run_id", "kind"],
                vec![feedback("ConfirmFlowCancellationEvidenceProjected", vec![])],
            ),
            protocol(
                "work_execution_launch_failure_evidence_projection",
                "LaunchFailureEvidenceProjectionRequested",
                &["binding_id", "run_id", "detail", "kind"],
                vec![feedback("ConfirmLaunchFailureEvidenceProjected", vec![])],
            ),
            protocol(
                "work_execution_work_closure",
                "WorkClosureRequested",
                &["binding_id"],
                vec![
                    feedback("ConfirmWorkClosed", vec![]),
                    feedback(
                        "RefuseWorkClosure",
                        vec![owner_detail("work_closure_refusal_detail")],
                    ),
                ],
            ),
        ],
        entry_inputs: vec![EntryInput {
            name: entry_input_id("bind_execution"),
            machine: mi_id("work_execution"),
            input_variant: iv_id("Bind"),
        }],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: [
            (
                "flow_launch_handoff",
                "FlowLaunchRequested",
                "work_execution_flow_launch",
            ),
            (
                "flow_observation_handoff",
                "FlowLaunchAccepted",
                "work_execution_flow_observation",
            ),
            (
                "uncertain_launch_handoff",
                "FlowLaunchUncertain",
                "work_execution_uncertain_launch_resolution",
            ),
            (
                "quarantined_launch_handoff",
                "FlowLaunchQuarantined",
                "work_execution_quarantined_launch_resolution",
            ),
            (
                "success_evidence_handoff",
                "EvidenceProjectionRequested",
                "work_execution_success_evidence_projection",
            ),
            (
                "failure_evidence_handoff",
                "FlowFailureEvidenceProjectionRequested",
                "work_execution_failure_evidence_projection",
            ),
            (
                "cancellation_evidence_handoff",
                "FlowCancellationEvidenceProjectionRequested",
                "work_execution_cancellation_evidence_projection",
            ),
            (
                "launch_failure_evidence_handoff",
                "LaunchFailureEvidenceProjectionRequested",
                "work_execution_launch_failure_evidence_projection",
            ),
            (
                "work_closure_handoff",
                "WorkClosureRequested",
                "work_execution_work_closure",
            ),
        ]
        .into_iter()
        .map(|(name, effect, protocol)| CompositionInvariant {
            name: name.into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("work_execution"),
                effect_variant: ev_id(effect),
                protocol_name: protocol_id(protocol),
            },
            statement: format!(
                "WorkExecution effect {effect} is realized only through its typed owner handoff"
            ),
            references_machines: vec![mi_id("work_execution")],
            references_actors: vec![
                act_id("work_execution_authority"),
                act_id("workgraph_flow_bridge_owner"),
            ],
        })
        .collect(),
        witnesses: vec![
            workgraph_flow_success_witness(),
            workgraph_flow_failure_witness(),
            workgraph_flow_cancellation_witness(),
            workgraph_flow_uncertain_abandonment_witness(),
            workgraph_flow_quarantine_witness(),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(workgraph_flow_witness_limits()),
        closed_world: true,
    }
}

fn workgraph_flow_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 12,
        pending_input_limit: 8,
        pending_route_limit: 0,
        delivered_route_limit: 0,
        emitted_effect_limit: 8,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

fn workgraph_flow_bind_input() -> CompositionWitnessInput {
    witness_input(
        "work_execution",
        "Bind",
        vec![
            witness_field("binding_id", Expr::String("binding_1".into())),
            witness_field("run_id", Expr::String("run_1".into())),
        ],
    )
}

fn workgraph_flow_success_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("workgraph_flow_success_closure"),
        preload_inputs: vec![workgraph_flow_bind_input()],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("work_execution", "BindExecution"),
            witness_transition("work_execution", "ObserveCompletedFlow"),
            witness_transition("work_execution", "CommitEvidenceProjection"),
            witness_transition("work_execution", "CommitWorkClosure"),
        ],
        expected_transition_order: vec![],
        state_limits: workgraph_flow_witness_limits(),
    }
}

fn workgraph_flow_failure_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("workgraph_flow_failure_evidence"),
        preload_inputs: vec![workgraph_flow_bind_input()],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("work_execution", "BindExecution"),
            witness_transition("work_execution", "ObserveFailedFlow"),
            witness_transition("work_execution", "CommitFlowFailureEvidenceProjection"),
        ],
        expected_transition_order: vec![],
        state_limits: workgraph_flow_witness_limits(),
    }
}

fn workgraph_flow_cancellation_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("workgraph_flow_cancellation_evidence"),
        preload_inputs: vec![workgraph_flow_bind_input()],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("work_execution", "BindExecution"),
            witness_transition("work_execution", "ObserveCanceledFlow"),
            witness_transition("work_execution", "CommitFlowCancellationEvidenceProjection"),
        ],
        expected_transition_order: vec![],
        state_limits: workgraph_flow_witness_limits(),
    }
}

fn workgraph_flow_uncertain_abandonment_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("workgraph_flow_uncertain_abandonment"),
        preload_inputs: vec![workgraph_flow_bind_input()],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("work_execution", "BindExecution"),
            witness_transition("work_execution", "RecordUncertainLaunch"),
            witness_transition("work_execution", "FailLaunch"),
            witness_transition("work_execution", "CommitLaunchFailureEvidenceProjection"),
        ],
        expected_transition_order: vec![
            witness_transition_order(
                "work_execution",
                "BindExecution",
                "work_execution",
                "RecordUncertainLaunch",
            ),
            witness_transition_order(
                "work_execution",
                "RecordUncertainLaunch",
                "work_execution",
                "FailLaunch",
            ),
            witness_transition_order(
                "work_execution",
                "FailLaunch",
                "work_execution",
                "CommitLaunchFailureEvidenceProjection",
            ),
        ],
        state_limits: workgraph_flow_witness_limits(),
    }
}

fn workgraph_flow_quarantine_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("workgraph_flow_launch_quarantine"),
        preload_inputs: vec![workgraph_flow_bind_input()],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("work_execution", "BindExecution"),
            witness_transition("work_execution", "QuarantineLaunch"),
            witness_transition("work_execution", "ObserveCompletedFlow"),
            witness_transition("work_execution", "CommitEvidenceProjection"),
            witness_transition("work_execution", "CommitWorkClosure"),
        ],
        expected_transition_order: vec![
            witness_transition_order(
                "work_execution",
                "BindExecution",
                "work_execution",
                "QuarantineLaunch",
            ),
            witness_transition_order(
                "work_execution",
                "QuarantineLaunch",
                "work_execution",
                "ObserveCompletedFlow",
            ),
            witness_transition_order(
                "work_execution",
                "ObserveCompletedFlow",
                "work_execution",
                "CommitEvidenceProjection",
            ),
            witness_transition_order(
                "work_execution",
                "CommitEvidenceProjection",
                "work_execution",
                "CommitWorkClosure",
            ),
        ],
        state_limits: workgraph_flow_witness_limits(),
    }
}

pub fn adaptive_mob_bundle_composition() -> CompositionSchema {
    let mut protocol_templates = comms_trust_bundle_composition()
        .handoff_protocols
        .into_iter()
        .filter(|protocol| protocol.producer_instance == mi_id("mob"))
        .collect::<Vec<_>>();
    protocol_templates.push(
        mob_destroy_session_ingress_bundle_composition()
            .handoff_protocols
            .into_iter()
            .next()
            .expect("mob destroy composition declares destroy-ingress protocol"),
    );
    let mut handoff_protocols = Vec::new();
    for (producer, owner) in [
        ("control_mob", "control_session_ingress_owner"),
        ("layer_mob", "layer_session_ingress_owner"),
    ] {
        for template in &protocol_templates {
            let mut protocol = template.clone();
            protocol.producer_instance = mi_id(producer);
            protocol.rust.module_path = format!(
                "crates/meerkat-mob/src/generated/protocol_adaptive_{producer}_{}.rs",
                template.name.as_str()
            )
            .into();
            if protocol.realizing_actor == act_id("mob_comms_trust_owner") {
                protocol.realizing_actor = act_id("adaptive_mob_comms_trust_owner");
            } else if protocol.realizing_actor == act_id("mob_destroy_session_ingress_owner") {
                protocol.realizing_actor = act_id(owner);
            }
            for feedback in &mut protocol.allowed_feedback_inputs {
                if feedback.machine_instance == mi_id("mob") {
                    feedback.machine_instance = mi_id(producer);
                }
            }
            handoff_protocols.push(protocol);
        }
    }

    CompositionSchema {
        name: comp_id("adaptive_mob_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("control_mob"),
                machine_name: mach_id("MobMachine"),
                actor: act_id("control_mob_authority"),
            },
            MachineInstance {
                instance_id: mi_id("layer_mob"),
                machine_name: mach_id("MobMachine"),
                actor: act_id("layer_mob_authority"),
            },
        ],
        actors: vec![
            machine_actor("control_mob_authority"),
            machine_actor("layer_mob_authority"),
            owner_actor("adaptive_mob_comms_trust_owner"),
            owner_actor("control_session_ingress_owner"),
            owner_actor("layer_session_ingress_owner"),
        ],
        handoff_protocols,
        entry_inputs: vec![],
        routes: vec![route(
            "layer_terminal_reaches_adaptive_kernel",
            "layer_mob",
            "FlowRunPublicResultClassified",
            "control_mob",
            RouteTargetKind::Input,
            "IngestLayerTerminal",
            &[
                owner_bind("adaptive_run_id"),
                owner_bind("layer_id"),
                owner_bind("attempt"),
                bind("result_class", "result"),
                owner_bind("actual_tokens"),
                owner_bind("actual_tool_calls"),
            ],
        )],
        route_target_selectors: vec![],
        driver: Some(CompositionDriver {
            name: driver_id("adaptive_mob_bundle_driver"),
            rust: CompositionDriverRustBinding {
                module_path: "crates/meerkat-mob/src/generated/adaptive_mob_bundle.rs".into(),
                driver_type: "AdaptiveMobBundleDriver".into(),
                store_plan_type: "AdaptiveMobBundleStorePlan".into(),
                work_type: "AdaptiveMobBundleWork".into(),
                decision_type: "AdaptiveMobBundleDecision".into(),
                required_imports: vec![],
            },
            watched_effects: vec![WatchedEffect {
                producer_instance: mi_id("layer_mob"),
                effect_variant: ev_id("FlowRunPublicResultClassified"),
            }],
            dispatch_routes: vec![DriverDispatchRoute {
                name: route_id("layer_terminal_reaches_adaptive_kernel"),
                target_instance: mi_id("control_mob"),
                target_kind: RouteTargetKind::Input,
                input_variant: RouteVariantId::Input(iv_id("IngestLayerTerminal")),
            }],
            refusal_closures: vec![],
        }),
        transaction_plans: vec![transaction_plan(
            "adaptive_layer_terminal_feedback",
            "ingest_layer_terminal",
            "adaptive bundle driver enriches a terminal layer-mob result with the stored adaptive run/layer context before feeding the control mob kernel",
            "AdaptiveMobBundleDriver::ingest_layer_terminal",
            &["layer_terminal_reaches_adaptive_kernel"],
        )],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "layer_terminal_feedback_route_present".into(),
                kind: CompositionInvariantKind::RoutePresent {
                    from_machine: mi_id("layer_mob"),
                    effect_variant: ev_id("FlowRunPublicResultClassified"),
                    to_machine: mi_id("control_mob"),
                    input_variant: rv(RouteTargetKind::Input, "IngestLayerTerminal"),
                },
                statement: "terminal layer-mob public result classification feeds the adaptive control mob through the canonical generated route".into(),
                references_machines: vec![mi_id("layer_mob"), mi_id("control_mob")],
                references_actors: vec![
                    act_id("layer_mob_authority"),
                    act_id("control_mob_authority"),
                ],
            },
            CompositionInvariant {
                name: "control_mob_destroying_session_ingress_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("control_mob"),
                    effect_variant: ev_id("RequestSessionIngressDetachForMobDestroy"),
                    protocol_name: protocol_id("mob_destroying_session_ingress"),
                },
                statement: "control mob destroy keeps the canonical detach-before-destroy session ingress handoff explicit inside the adaptive bundle".into(),
                references_machines: vec![mi_id("control_mob")],
                references_actors: vec![
                    act_id("control_mob_authority"),
                    act_id("control_session_ingress_owner"),
                ],
            },
            CompositionInvariant {
                name: "layer_mob_destroying_session_ingress_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("layer_mob"),
                    effect_variant: ev_id("RequestSessionIngressDetachForMobDestroy"),
                    protocol_name: protocol_id("mob_destroying_session_ingress"),
                },
                statement: "layer mob destroy keeps the canonical detach-before-destroy session ingress handoff explicit inside the adaptive bundle".into(),
                references_machines: vec![mi_id("layer_mob")],
                references_actors: vec![
                    act_id("layer_mob_authority"),
                    act_id("layer_session_ingress_owner"),
                ],
            },
        ],
        witnesses: vec![CompositionWitness {
            name: witness_id("layer_terminal_feedback"),
            preload_inputs: vec![witness_input(
                "layer_mob",
                "ClassifyFlowRunPublicResult",
                vec![
                    witness_field("run_id", Expr::String("runid_1".into())),
                    witness_field("status", named_variant("FlowRunStatus", "Completed")),
                ],
            )],
            expected_routes: vec![route_id("layer_terminal_reaches_adaptive_kernel")],
            expected_scheduler_rules: vec![],
            expected_states: vec![],
            expected_transitions: vec![witness_transition(
                "layer_mob",
                "ClassifyFlowRunPublicResultSuccessRunning",
            )],
            expected_transition_order: vec![],
            state_limits: adaptive_mob_ci_limits(),
        }],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 1,
        ci_limits: Some(adaptive_mob_ci_limits()),
        // Adaptive bundles are dynamic: the driver provisions concrete
        // sessions/layer mobs through runtime surfaces, so the composition
        // declares the adaptive MobMachine handoff protocols and driver
        // feedback path without claiming a closed set of session routes.
        closed_world: false,
    }
}

fn machine_actor(name: &str) -> ActorSchema {
    ActorSchema {
        name: act_id(name),
        kind: ActorKind::Machine,
    }
}

fn route(
    name: &str,
    from_machine: &str,
    effect_variant: &str,
    to_machine: &str,
    target_kind: RouteTargetKind,
    input_variant: &str,
    bindings: &[RouteFieldBinding],
) -> Route {
    Route {
        name: route_id(name),
        from_machine: mi_id(from_machine),
        effect_variant: ev_id(effect_variant),
        to: RouteTarget::new(mi_id(to_machine), rv(target_kind, input_variant)),
        bindings: bindings.to_vec(),
        delivery: RouteDelivery::Immediate,
        teardown: None,
    }
}

fn bind(to_field: &str, from_field: &str) -> RouteFieldBinding {
    RouteFieldBinding {
        to_field: fld_id(to_field),
        source: RouteBindingSource::Field {
            from_field: fld_id(from_field),
            allow_named_alias: false,
        },
    }
}

fn owner_bind(to_field: &str) -> RouteFieldBinding {
    RouteFieldBinding {
        to_field: fld_id(to_field),
        source: RouteBindingSource::OwnerProvided,
    }
}

fn refusal_effect_bind(input_field: &str, effect_field: &str) -> DriverRefusalFieldBinding {
    DriverRefusalFieldBinding {
        input_field: fld_id(input_field),
        source: DriverRefusalFieldSource::EffectField(fld_id(effect_field)),
    }
}

fn refusal_code_bind(input_field: &str) -> DriverRefusalFieldBinding {
    DriverRefusalFieldBinding {
        input_field: fld_id(input_field),
        source: DriverRefusalFieldSource::ConsumerErrorCode,
    }
}

fn refusal_message_bind(input_field: &str) -> DriverRefusalFieldBinding {
    DriverRefusalFieldBinding {
        input_field: fld_id(input_field),
        source: DriverRefusalFieldSource::ConsumerErrorMessage,
    }
}

fn witness_input(
    machine: &str,
    input_variant: &str,
    fields: Vec<CompositionWitnessField>,
) -> CompositionWitnessInput {
    CompositionWitnessInput {
        machine: mi_id(machine),
        input_variant: iv_id(input_variant),
        fields,
    }
}

fn witness_field(field: &str, expr: Expr) -> CompositionWitnessField {
    CompositionWitnessField {
        field: fld_id(field),
        expr,
    }
}

fn witness_transition(machine: &str, transition: &str) -> CompositionWitnessTransition {
    CompositionWitnessTransition {
        machine: mi_id(machine),
        transition: transition_id(transition),
    }
}

fn witness_transition_order(
    earlier_machine: &str,
    earlier_transition: &str,
    later_machine: &str,
    later_transition: &str,
) -> CompositionWitnessTransitionOrder {
    CompositionWitnessTransitionOrder {
        earlier: witness_transition(earlier_machine, earlier_transition),
        later: witness_transition(later_machine, later_transition),
    }
}

fn named_variant(enum_name: &str, variant: &str) -> Expr {
    Expr::NamedVariant {
        enum_name: enum_type_id(enum_name),
        variant: enum_variant_id(variant),
    }
}

fn some_string(value: &str) -> Expr {
    Expr::Some(Box::new(Expr::String(value.into())))
}

fn plain_string(value: &str) -> Expr {
    Expr::String(value.into())
}

// The seam route owns no runtime epoch (MobMachine holds no such fact), so the
// witness registers the session epochless: the mob-owned route and the
// epochless registration agree, which is what the routed binding then asserts.
// Resolving the truthful entry epoch is the owning shell's job, outside this
// composition.
fn seam_runtime_session_registration_input() -> CompositionWitnessInput {
    witness_input(
        "meerkat",
        "RegisterSession",
        vec![
            witness_field("session_id", Expr::String("sessionid_1".into())),
            witness_field("runtime_epoch_id", Expr::None),
            witness_field("initial_run_start_holds", Expr::EmptySet),
        ],
    )
}

fn seam_authorize_spawn_profile_input() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "AuthorizeSpawnProfile",
        vec![
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("profile_name", Expr::String("profile_1".into())),
            witness_field("model", Expr::String("model_1".into())),
            witness_field("profile_material_digest", Expr::String("digest_1".into())),
            witness_field("tool_config_digest", Expr::String("toolconfig_1".into())),
            witness_field("skills_digest", Expr::String("skills_1".into())),
            witness_field("provider_params_digest", Expr::None),
            witness_field("output_schema_digest", Expr::None),
            witness_field("external_addressable", Expr::Bool(true)),
            witness_field("resolved_spec_digest", Expr::None),
        ],
    )
}

// Spawn is now a machine-driven phase ladder (BeginSpawnExec opener ->
// CommitSpawnMembership -> CommitSpawnActivation). The `RequestRuntimeBinding`
// effect that the cross-machine routes depend on is emitted by
// `CommitSpawnMembershipFresh` (the renamed `SpawnRunningFresh`), NOT by the
// opener — so the seam witnesses DRIVE the ladder to MembershipCommitted via two
// preload inputs (BeginSpawnExec, then CommitSpawnMembership). The ladder tracks
// no per-step obligations, so no obligation-close input is needed in between.
fn seam_begin_spawn_exec_input() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "BeginSpawnExec",
        vec![
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("agent_runtime_id", Expr::String("agentruntimeid_1".into())),
            witness_field("fence_token", Expr::U64(1)),
            witness_field("generation", Expr::U64(0)),
            witness_field("profile_material_digest", Expr::String("digest_1".into())),
            witness_field("external_addressable", Expr::Bool(true)),
            witness_field(
                "runtime_mode",
                named_variant("SpawnPolicyRuntimeMode", "AutonomousHost"),
            ),
            witness_field("bridge_session_id", some_string("sessionid_1")),
            witness_field("replacing", Expr::None),
            witness_field("placement", Expr::None),
            witness_field("workgraph_required", Expr::Bool(false)),
            witness_field("rust_bundles_present", Expr::Bool(false)),
            witness_field("per_spawn_external_tools_present", Expr::Bool(false)),
            witness_field("mob_default_external_tools_present", Expr::Bool(false)),
            witness_field("default_llm_client_override_present", Expr::Bool(false)),
            witness_field("host_surface_mcp_allowlist_present", Expr::Bool(false)),
            witness_field("inherited_tool_filter_present", Expr::Bool(false)),
            witness_field("shell_env_present", Expr::Bool(false)),
            witness_field("mcp_stdio_env_present", Expr::Bool(false)),
            witness_field("mcp_http_headers_present", Expr::Bool(false)),
            witness_field("memory_required", Expr::Bool(false)),
            witness_field("mcp_required", Expr::Bool(false)),
            witness_field("resume_session_id", Expr::None),
            witness_field("placed_spawn_id", Expr::None),
            witness_field("placed_provision_operation_id", Expr::None),
            witness_field("placed_operation_owner_session_id", Expr::None),
            witness_field("effective_profile_override_present", Expr::Bool(false)),
            witness_field("effective_model_override_present", Expr::Bool(false)),
            witness_field("entry_custody", Expr::Bool(false)),
            witness_field("created_custody", Expr::Bool(false)),
            witness_field("member_work_orders_required", Expr::Bool(false)),
        ],
    )
}

fn seam_commit_spawn_membership_input() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "CommitSpawnMembership",
        vec![
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("agent_runtime_id", Expr::String("agentruntimeid_1".into())),
            witness_field("fence_token", Expr::U64(1)),
            witness_field("generation", Expr::U64(0)),
            witness_field("profile_material_digest", Expr::String("digest_1".into())),
            witness_field("external_addressable", Expr::Bool(true)),
            witness_field(
                "runtime_mode",
                named_variant("SpawnPolicyRuntimeMode", "AutonomousHost"),
            ),
            witness_field("bridge_session_id", some_string("sessionid_1")),
            witness_field("replacing", Expr::None),
            witness_field("member_peer_endpoint", Expr::None),
            witness_field("spec_digest_echo", Expr::None),
            witness_field("ack_engine_version", Expr::None),
            witness_field("placed_spawn_id", Expr::None),
            witness_field("provision_operation_id", Expr::None),
            witness_field("definition_wiring_exempt", Expr::Bool(false)),
        ],
    )
}

fn seam_submit_work_input() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "SubmitWork",
        vec![
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("agent_runtime_id", Expr::String("agentruntimeid_1".into())),
            witness_field("fence_token", Expr::U64(1)),
            witness_field("expected_session_id", Expr::None),
            witness_field("work_id", Expr::String("workid_1".into())),
            witness_field("origin", named_variant("WorkOrigin", "External")),
            witness_field(
                "content_attribution",
                named_variant("WorkContentAttribution", "Conversational"),
            ),
        ],
    )
}

fn seam_retire_input() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "Retire",
        vec![
            witness_field("mob_id", Expr::String("mobid_1".into())),
            witness_field("agent_runtime_id", Expr::String("agentruntimeid_1".into())),
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("generation", Expr::U64(0)),
            witness_field("releasing", some_string("sessionid_1")),
            witness_field("session_id", some_string("sessionid_1")),
        ],
    )
}

/// A scoped retire of `agentidentity_1` naming the given runtime id, fence
/// and session.
fn seam_retire_at_scope_input(
    agent_runtime_id: &str,
    fence_token: u64,
    session_id: &str,
) -> CompositionWitnessInput {
    witness_input(
        "mob",
        "RetireAtScope",
        vec![
            witness_field("agent_identity", Expr::String("agentidentity_1".into())),
            witness_field("agent_runtime_id", Expr::String(agent_runtime_id.into())),
            witness_field("fence_token", Expr::U64(fence_token)),
            witness_field("session_id", Expr::String(session_id.into())),
        ],
    )
}

fn seam_destroy_mob_signal() -> CompositionWitnessInput {
    witness_input(
        "mob",
        "DestroyMob",
        vec![witness_field(
            "session_id",
            Expr::String("sessionid_1".into()),
        )],
    )
}

/// Unregistering a mob-bound registration leaves its member Dormant,
/// never Live. The spawned member is Live and records the bound registration's
/// epoch (runtime_bound_reaches_mob); the runtime's unregister saga ends in
/// UnregisterSessionAttached, whose RuntimeRegistrationReleased reaches the mob
/// as ReleaseMemberMaterialization and takes the Released arm (Live -> Dormant,
/// epoch cleared), after the unregister.
fn registration_release_leaves_member_dormant_witness() -> CompositionWitness {
    let unregister_identity = || {
        vec![
            witness_field("session_id", Expr::String("sessionid_1".into())),
            witness_field("agent_runtime_id", some_string("agentruntimeid_1")),
            witness_field("fence_token", Expr::Some(Box::new(Expr::U64(1)))),
            witness_field("generation", Expr::Some(Box::new(Expr::U64(0)))),
            witness_field("runtime_epoch_id", Expr::None),
        ]
    };
    let mut begin_unregister = unregister_identity();
    begin_unregister.push(witness_field(
        "queued_inputs",
        named_variant("UnregisterQueuedInputsDisposition", "Stop"),
    ));
    begin_unregister.push(witness_field("requeue_max_age_ms", Expr::U64(0)));
    let drain_closed = |input: &str| {
        witness_input(
            "meerkat",
            input,
            vec![
                witness_field("session_id", Expr::String("sessionid_1".into())),
                witness_field("forced_abort", Expr::Bool(false)),
            ],
        )
    };
    CompositionWitness {
        name: witness_id("registration_release_leaves_member_dormant"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            witness_input("meerkat", "BeginUnregisterSession", begin_unregister),
            drain_closed("RuntimeLoopStoppedForUnregister"),
            drain_closed("CommsDrainExitedForUnregister"),
            witness_input(
                "meerkat",
                "CompletionWaitersResolvedForUnregister",
                vec![witness_field(
                    "session_id",
                    Expr::String("sessionid_1".into()),
                )],
            ),
            witness_input("meerkat", "UnregisterSession", unregister_identity()),
        ],
        expected_routes: vec![
            route_id("binding_request_reaches_meerkat"),
            route_id("runtime_bound_reaches_mob"),
            route_id("runtime_registration_released_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("meerkat", "BeginUnregisterSessionAttached"),
            witness_transition("meerkat", "RuntimeLoopStoppedForUnregisterAttached"),
            witness_transition("meerkat", "CommsDrainExitedForUnregisterAttached"),
            witness_transition("meerkat", "CompletionWaitersResolvedForUnregisterAttached"),
            witness_transition("meerkat", "UnregisterSessionAttached"),
            witness_transition("mob", "ReleaseMemberMaterializationReleasedRunning"),
        ],
        expected_transition_order: vec![
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("mob", "ObserveRuntimeReady"),
                later: witness_transition("meerkat", "UnregisterSessionAttached"),
            },
            CompositionWitnessTransitionOrder {
                earlier: witness_transition("meerkat", "UnregisterSessionAttached"),
                later: witness_transition("mob", "ReleaseMemberMaterializationReleasedRunning"),
            },
        ],
        // 10 injects + 13 transitions + 3 route deliveries. The script
        // observes 13 inputs (10 injected, 3 routed), above the seam default's
        // bound of pending inputs + delivered routes + 2.
        state_limits: CompositionStateLimits {
            pending_input_limit: 8,
            ..meerkat_mob_seam_witness_limits(28, 3, 26)
        },
    }
}

/// A mob member's registration is Composition-owned (its binding request is
/// the composition's routed placement), so an empty resume keeps it serving:
/// the KeepServing verdict, never the standalone teardown, and the
/// registration stays Attached with no release for the mob.
fn empty_resume_keeps_member_live_witness() -> CompositionWitness {
    let keep_serving =
        || witness_transition("meerkat", "ResolveEmptyResumeRetirementKeepServingAttached");
    CompositionWitness {
        name: witness_id("empty_resume_keeps_member_live"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            witness_input(
                "meerkat",
                "ResolveEmptyResumeRetirement",
                vec![witness_field("queued_input_present", Expr::Bool(false))],
            ),
        ],
        expected_routes: vec![
            route_id("binding_request_reaches_meerkat"),
            route_id("runtime_bound_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![CompositionWitnessState {
            machine: mi_id("meerkat"),
            phase: Some(phase_id("Attached")),
            fields: vec![witness_field(
                "residency_owner",
                named_variant("SessionResidencyOwner", "Composition"),
            )],
        }],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            keep_serving(),
        ],
        expected_transition_order: vec![CompositionWitnessTransitionOrder {
            earlier: witness_transition("meerkat", "PrepareBindingsIdle"),
            later: keep_serving(),
        }],
        // 6 injects + 8 transitions + 2 route deliveries.
        state_limits: meerkat_mob_seam_witness_limits(20, 2, 16),
    }
}

fn basic_round_trip_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("basic_round_trip"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            seam_submit_work_input(),
        ],
        expected_routes: vec![
            route_id("binding_request_reaches_meerkat"),
            route_id("work_request_reaches_meerkat"),
            route_id("runtime_bound_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            // Machine-driven spawn phase ladder: opener -> commit. The membership
            // commit (renamed SpawnRunningFresh) is what emits RequestRuntimeBinding,
            // so both must be takeable in Next. No obligation-close step in between.
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("mob", "SubmitWorkRunningExternal"),
            witness_transition("meerkat", "IngestAttached"),
        ],
        expected_transition_order: vec![],
        // Shorter ladder: 4 preload inputs (-1 event-close) and 8 expected
        // transitions (-1 closer). CommitSpawnMembershipFresh now emits only the
        // 4 verbatim membership effects (the 2 post-commit Request* nudges are
        // gone), and BeginSpawnExecFresh emits nothing. Path effect total = 7
        // (Authorize 1 + Commit 4 + PrepareBindings 1 + SubmitWork 1); steps ~15
        // (4 injects + 8 transitions + 3 route deliveries).
        state_limits: meerkat_mob_seam_witness_limits(19, 3, 11),
    }
}

fn retire_runtime_path_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("retire_runtime_path"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            seam_retire_input(),
        ],
        expected_routes: vec![
            route_id("retire_request_reaches_meerkat"),
            route_id("runtime_retired_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            // Machine-driven spawn phase ladder (see basic_round_trip_witness).
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("mob", "RetireRunningReleasing"),
            witness_transition("meerkat", "RetireRequestedFromIdle"),
            witness_transition("mob", "ObserveRuntimeRetired"),
        ],
        expected_transition_order: vec![],
        // Shorter ladder (-1 preload, -1 closer transition); fewer spawn effects.
        // Path effect total = 13 (Authorize 1 + Commit 4 + PrepareBindings 1 +
        // RetireRunningReleasing 5 + RetireRequested 1 + ObserveRetired 1); steps
        // ~17 (4 injects + 9 transitions + 4 route deliveries).
        state_limits: meerkat_mob_seam_witness_limits(21, 4, 16),
    }
}

/// A Stop quiesce takes the Stop arm (which emits HoldMemberRunStarts), the
/// mob stops, Resume releases (ResumeStopped emits ReleaseMemberRunStarts),
/// and a later Destroy quiesce takes the non-Stop arm (which never holds).
/// Both quiesce arms are in the script, so a guard that lets either intent
/// take the other arm leaves an expected arm unobserved.
fn stop_holds_and_resume_releases_member_run_starts_witness() -> CompositionWitness {
    let quiesce = |intent: &str| {
        witness_input(
            "mob",
            "BeginPlacedCompletionLifecycleQuiesce",
            vec![witness_field(
                "intent",
                named_variant("PlacedCompletionLifecycleIntentKind", intent),
            )],
        )
    };
    let order = |earlier: &str, later: &str| CompositionWitnessTransitionOrder {
        earlier: witness_transition("mob", earlier),
        later: witness_transition("mob", later),
    };
    CompositionWitness {
        name: witness_id("stop_holds_and_resume_releases_member_run_starts"),
        preload_inputs: vec![
            quiesce("Stop"),
            witness_input("mob", "Stop", vec![]),
            witness_input("mob", "Resume", vec![]),
            quiesce("Destroy"),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("mob", "BeginPlacedCompletionLifecycleQuiesceFreshStop"),
            witness_transition("mob", "StopRunning"),
            witness_transition("mob", "ResumeStopped"),
            witness_transition("mob", "BeginPlacedCompletionLifecycleQuiesceFresh"),
        ],
        expected_transition_order: vec![
            order(
                "BeginPlacedCompletionLifecycleQuiesceFreshStop",
                "StopRunning",
            ),
            order("StopRunning", "ResumeStopped"),
            order(
                "ResumeStopped",
                "BeginPlacedCompletionLifecycleQuiesceFresh",
            ),
        ],
        state_limits: meerkat_mob_seam_witness_limits(12, 0, 12),
    }
}

fn destroy_runtime_path_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("destroy_runtime_path"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            witness_input(
                "mob",
                "BeginPlacedCompletionLifecycleQuiesce",
                vec![witness_field(
                    "intent",
                    named_variant("PlacedCompletionLifecycleIntentKind", "Destroy"),
                )],
            ),
            seam_destroy_mob_signal(),
        ],
        expected_routes: vec![
            route_id("destroy_request_reaches_meerkat"),
            route_id("runtime_destroyed_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            // Machine-driven spawn phase ladder (see basic_round_trip_witness).
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("mob", "BeginPlacedCompletionLifecycleQuiesceFresh"),
            witness_transition("mob", "DestroyMob"),
            witness_transition("meerkat", "Destroy"),
        ],
        expected_transition_order: vec![],
        // Shorter ladder (-1 preload, -1 closer transition); fewer spawn effects.
        // Path effect total = 8 (Authorize 1 + Commit 4 + PrepareBindings 1 +
        // DestroyMob 1 + Destroy 1); steps ~16 (4 injects + 8 transitions + 4
        // route deliveries).
        state_limits: meerkat_mob_seam_witness_limits(22, 4, 13),
    }
}

/// A scope captured at spawn names the current incarnation: RetireAtScope
/// answers Current, and the Retire input it admits then retires that
/// incarnation through the runtime.
fn retire_at_scope_current_then_retire_witness() -> CompositionWitness {
    let order = |earlier: &str, later: &str| CompositionWitnessTransitionOrder {
        earlier: witness_transition("mob", earlier),
        later: witness_transition("mob", later),
    };
    CompositionWitness {
        name: witness_id("retire_at_scope_current_then_retire"),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            seam_retire_at_scope_input("agentruntimeid_1", 1, "sessionid_1"),
            seam_retire_input(),
        ],
        expected_routes: vec![
            route_id("retire_request_reaches_meerkat"),
            route_id("runtime_retired_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("mob", "RetireAtScopeCurrentRunning"),
            witness_transition("mob", "RetireRunningReleasing"),
            witness_transition("meerkat", "RetireRequestedFromIdle"),
            witness_transition("mob", "ObserveRuntimeRetired"),
        ],
        expected_transition_order: vec![
            order("CommitSpawnMembershipFresh", "RetireAtScopeCurrentRunning"),
            order("RetireAtScopeCurrentRunning", "RetireRunningReleasing"),
        ],
        // retire_runtime_path plus one inject, one transition and its one
        // RetireAtScopeResolved effect.
        state_limits: meerkat_mob_seam_witness_limits(23, 4, 17),
    }
}

/// Before any member is spawned, no incarnation of the identity is current.
fn retire_at_scope_no_current_incarnation_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("retire_at_scope_no_current_incarnation"),
        preload_inputs: vec![seam_retire_at_scope_input(
            "agentruntimeid_1",
            1,
            "sessionid_1",
        )],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![witness_transition(
            "mob",
            "RetireAtScopeNoCurrentIncarnationRunning",
        )],
        expected_transition_order: vec![],
        state_limits: meerkat_mob_seam_witness_limits(6, 0, 2),
    }
}

/// The spawned incarnation's fence is 1; a scope naming fence 2 names an
/// incarnation that is not current.
fn retire_at_scope_stale_fence_token_witness() -> CompositionWitness {
    retire_at_scope_refused_after_spawn_witness(
        "retire_at_scope_stale_fence_token",
        seam_retire_at_scope_input("agentruntimeid_1", 2, "sessionid_1"),
        "RetireAtScopeStaleFenceTokenRunning",
    )
}

/// The spawned incarnation is bound to sessionid_1; a scope naming its
/// runtime and fence but sessionid_2 names a session it does not hold.
fn retire_at_scope_stale_session_binding_witness() -> CompositionWitness {
    retire_at_scope_refused_after_spawn_witness(
        "retire_at_scope_stale_session_binding",
        seam_retire_at_scope_input("agentruntimeid_1", 1, "sessionid_2"),
        "RetireAtScopeStaleSessionBindingRunning",
    )
}

/// Spawns `agentidentity_1` (runtime agentruntimeid_1, fence 1, sessionid_1)
/// through the binding round trip, then answers `scope` with the `refusal`
/// arm. A scripted witness steps only through its expected transitions, so
/// every arm on the spawn path is listed.
fn retire_at_scope_refused_after_spawn_witness(
    name: &str,
    scope: CompositionWitnessInput,
    refusal: &str,
) -> CompositionWitness {
    CompositionWitness {
        name: witness_id(name),
        preload_inputs: vec![
            witness_input("meerkat", "Initialize", vec![]),
            seam_runtime_session_registration_input(),
            seam_authorize_spawn_profile_input(),
            seam_begin_spawn_exec_input(),
            seam_commit_spawn_membership_input(),
            scope,
        ],
        expected_routes: vec![
            route_id("binding_request_reaches_meerkat"),
            route_id("runtime_bound_reaches_mob"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("meerkat", "Initialize"),
            witness_transition("meerkat", "RegisterSessionIdle"),
            witness_transition("mob", "AuthorizeSpawnProfileRunning"),
            witness_transition("mob", "BeginSpawnExecFresh"),
            witness_transition("mob", "CommitSpawnMembershipFresh"),
            witness_transition("meerkat", "PrepareBindingsIdle"),
            witness_transition("mob", "ObserveRuntimeReady"),
            witness_transition("mob", refusal),
        ],
        expected_transition_order: vec![witness_transition_order(
            "mob",
            "ObserveRuntimeReady",
            "mob",
            refusal,
        )],
        // basic_round_trip's spawn half plus the refusal: 15 steps (5 injects,
        // 8 transitions, 2 route deliveries) and 7 effects (Authorize 1 +
        // Commit 4 + PrepareBindings 1 + RetireAtScopeResolved 1).
        state_limits: meerkat_mob_seam_witness_limits(19, 3, 11),
    }
}
/// A completed mob retires nothing: after the Complete quiesce and
/// MarkCompleted, RetireAtScope answers MobNotRunning.
fn retire_at_scope_mob_not_running_witness() -> CompositionWitness {
    let order = |earlier: &str, later: &str| CompositionWitnessTransitionOrder {
        earlier: witness_transition("mob", earlier),
        later: witness_transition("mob", later),
    };
    CompositionWitness {
        name: witness_id("retire_at_scope_mob_not_running"),
        preload_inputs: vec![
            witness_input(
                "mob",
                "BeginPlacedCompletionLifecycleQuiesce",
                vec![witness_field(
                    "intent",
                    named_variant("PlacedCompletionLifecycleIntentKind", "Complete"),
                )],
            ),
            witness_input("mob", "MarkCompleted", vec![]),
            seam_retire_at_scope_input("agentruntimeid_1", 1, "sessionid_1"),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("mob", "BeginPlacedCompletionLifecycleQuiesceFresh"),
            witness_transition("mob", "MarkCompleted"),
            witness_transition("mob", "RetireAtScopeMobNotRunningCompleted"),
        ],
        expected_transition_order: vec![
            order(
                "BeginPlacedCompletionLifecycleQuiesceFresh",
                "MarkCompleted",
            ),
            order("MarkCompleted", "RetireAtScopeMobNotRunningCompleted"),
        ],
        state_limits: meerkat_mob_seam_witness_limits(12, 0, 12),
    }
}

fn effect_extractor_rust_binding(
    module_path: &str,
    required_imports: &[&str],
    effect_enum_path: &str,
    transition_type_path: &str,
) -> ProtocolRustBinding {
    ProtocolRustBinding {
        module_path: module_path.into(),
        generation_mode: ProtocolGenerationMode::EffectExtractor,
        required_imports: required_imports
            .iter()
            .map(|import| (*import).into())
            .collect(),
        authority_type_path: None,
        mutator_trait_path: None,
        input_enum_path: None,
        effect_enum_path: Some(effect_enum_path.into()),
        transition_type_path: Some(transition_type_path.into()),
        error_type_path: None,
        executor_trigger_input_variant: None,
        bridge_source_type_path: None,
        helper_return_shape: ProtocolHelperReturnShape::Obligations,
        handle_trait_path: None,
        handle_feedback_bindings: vec![],
        input_payload_module_path: None,
        additional_modes: vec![],
    }
}

struct TrustHandoffProtocolSpec<'a> {
    name: &'a str,
    producer_instance: &'a str,
    effect_variant: &'a str,
    realizing_actor: &'a str,
    source_kind: CommsTrustAuthoritySourceKind,
    row_owner_kind: Option<CommsTrustAuthoritySourceKind>,
    allowed_operations: &'a [CommsTrustAuthorityOperation],
    obligation_fields: &'a [&'a str],
    module_path: &'a str,
    required_imports: &'a [&'a str],
    effect_enum_path: &'a str,
    transition_type_path: &'a str,
}

fn trust_handoff_protocol(spec: TrustHandoffProtocolSpec<'_>) -> EffectHandoffProtocol {
    EffectHandoffProtocol {
        name: protocol_id(spec.name),
        producer_instance: mi_id(spec.producer_instance),
        effect_variant: ev_id(spec.effect_variant),
        realizing_actor: act_id(spec.realizing_actor),
        correlation_fields: spec
            .obligation_fields
            .iter()
            .map(|field| fld_id(field))
            .collect(),
        obligation_fields: spec
            .obligation_fields
            .iter()
            .map(|field| fld_id(field))
            .collect(),
        allowed_feedback_inputs: vec![],
        closure_policy: ClosurePolicy::PublicationOnly,
        liveness_annotation: Some(
            "generated authority publication is consumed by the owning runtime; no source-machine feedback is declared"
                .into(),
        ),
        comms_trust_authority: Some(CommsTrustAuthorityProtocol {
            source_kind: spec.source_kind,
            row_owner_kind: spec.row_owner_kind,
            allowed_operations: spec.allowed_operations.to_vec(),
        }),
        durable_marker: None,
        teardown: None,
        rust: effect_extractor_rust_binding(
            spec.module_path,
            spec.required_imports,
            spec.effect_enum_path,
            spec.transition_type_path,
        ),
    }
}

fn transaction_plan(
    name: &str,
    trigger: &str,
    description: &str,
    store_primitive: &str,
    route_names: &[&str],
) -> CompositionTransactionPlan {
    CompositionTransactionPlan {
        name: tx_plan_id(name),
        trigger: tx_trigger_id(trigger),
        description: description.into(),
        store_primitive: store_primitive_id(store_primitive),
        // Routes this plan's store primitive atomically realizes. An
        // owner-provided route binding (which carries no producer-side type) is
        // anchored by declaring its route here, satisfying the composition's
        // OwnerProvided fail-closed check via an explicit synchronous-transaction
        // contract rather than silent unconstrained owner trust.
        route_names: route_names.iter().map(|r| route_id(r)).collect(),
        protocol_names: vec![],
    }
}

fn witness(name: &str, expected_routes: &[&str]) -> CompositionWitness {
    CompositionWitness {
        name: witness_id(name),
        preload_inputs: vec![],
        expected_routes: expected_routes.iter().map(|r| route_id(r)).collect(),
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![],
        expected_transition_order: vec![],
        state_limits: default_ci_limits(),
    }
}

fn revision_supersede_route_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("revision_supersede_route"),
        preload_inputs: vec![witness_input(
            "schedule",
            "Revise",
            vec![
                witness_field("trigger_key", Expr::String("triggerkey_1".into())),
                witness_field(
                    "target_binding_key",
                    Expr::String("targetbindingid_1".into()),
                ),
                witness_field("misfire_policy", named_variant("MisfirePolicy", "Skip")),
                witness_field(
                    "overlap_policy",
                    named_variant("OverlapPolicy", "SkipIfRunning"),
                ),
                witness_field(
                    "missing_target_policy",
                    named_variant("MissingTargetPolicy", "MarkMisfired"),
                ),
                witness_field("planning_horizon_days", Expr::U64(1)),
                witness_field("planning_horizon_occurrences", Expr::U64(2)),
                witness_field("at_utc_ms", Expr::U64(1)),
            ],
        )],
        expected_routes: vec![route_id("revision_supersede_enters_occurrence_authority")],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![witness_transition("schedule", "ReviseActive")],
        expected_transition_order: vec![],
        state_limits: schedule_supersede_route_witness_limits(),
    }
}

/// Pause then Resume returns the schedule to Active without a revision bump,
/// so neither step supersedes pending occurrences (no route fires).
fn pause_resume_without_revision_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("pause_resume_without_revision"),
        preload_inputs: vec![
            witness_input(
                "schedule",
                "Pause",
                vec![witness_field("at_utc_ms", Expr::U64(1))],
            ),
            witness_input(
                "schedule",
                "Resume",
                vec![witness_field("at_utc_ms", Expr::U64(2))],
            ),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![CompositionWitnessState {
            machine: mi_id("schedule"),
            phase: Some(phase_id("Active")),
            fields: vec![witness_field("revision", Expr::U64(1))],
        }],
        expected_transitions: vec![
            witness_transition("schedule", "PauseActiveOrPaused"),
            witness_transition("schedule", "ResumeActiveOrPaused"),
        ],
        expected_transition_order: vec![witness_transition_order(
            "schedule",
            "PauseActiveOrPaused",
            "schedule",
            "ResumeActiveOrPaused",
        )],
        state_limits: CompositionStateLimits {
            step_limit: 3,
            pending_input_limit: 2,
            pending_route_limit: 0,
            delivered_route_limit: 0,
            emitted_effect_limit: 2,
            seq_limit: 0,
            set_limit: 0,
            map_limit: 0,
        },
    }
}

fn occurrence_supersede_ack_route_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("occurrence_supersede_ack_route"),
        preload_inputs: vec![witness_input(
            "occurrence",
            "Supersede",
            vec![
                witness_field("superseded_by_revision", Expr::U64(2)),
                witness_field("at_utc_ms", Expr::U64(1)),
            ],
        )],
        expected_routes: vec![route_id("occurrence_supersede_ack_returns_to_schedule")],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![witness_transition("occurrence", "SupersedePendingOrLive")],
        expected_transition_order: vec![],
        state_limits: schedule_supersede_route_witness_limits(),
    }
}

fn some_u64(value: u64) -> Expr {
    Expr::Some(Box::new(Expr::U64(value)))
}

fn auth_witness_limits(step_limit: u32, pending_input_limit: u32) -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit,
        pending_input_limit,
        pending_route_limit: 0,
        delivered_route_limit: 0,
        emitted_effect_limit: step_limit,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

/// A credential acquired with expiry 1 is observed fresh at time 0 (window 0)
/// and expired at time 1 (window 0): the zero-window boundary, where the
/// credential's expiry equals the observation time, classifies as Expired.
fn auth_freshness_expiry_witness() -> CompositionWitness {
    let observe = |now: u64| {
        witness_input(
            "auth_machine",
            "ObserveCredentialFreshness",
            vec![
                witness_field("now_ts", Expr::U64(now)),
                witness_field("refresh_window_secs", Expr::U64(0)),
            ],
        )
    };
    CompositionWitness {
        name: witness_id("freshness_expiry"),
        preload_inputs: vec![
            witness_input(
                "auth_machine",
                "Acquire",
                vec![
                    witness_field("expires_at_ts", some_u64(1)),
                    witness_field("credential_published_at_millis", Expr::U64(1)),
                    witness_field("credential_material_fingerprint", Expr::None),
                ],
            ),
            observe(0),
            observe(2),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![CompositionWitnessState {
            machine: mi_id("auth_machine"),
            phase: Some(phase_id("Expired")),
            fields: vec![],
        }],
        expected_transitions: vec![
            witness_transition("auth_machine", "Acquire"),
            witness_transition("auth_machine", "ObserveCredentialFreshnessValid"),
            witness_transition("auth_machine", "ObserveCredentialFreshnessExpiredFromValid"),
        ],
        expected_transition_order: vec![witness_transition_order(
            "auth_machine",
            "ObserveCredentialFreshnessValid",
            "auth_machine",
            "ObserveCredentialFreshnessExpiredFromValid",
        )],
        state_limits: auth_witness_limits(4, 3),
    }
}

/// A credential inside its refresh window (expiry 2, now 1, window 2) becomes
/// Expiring, refresh begins and completes with a later expiry, returning the
/// lifecycle to Valid.
fn auth_expiring_refresh_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("expiring_refresh"),
        preload_inputs: vec![
            witness_input(
                "auth_machine",
                "Acquire",
                vec![
                    witness_field("expires_at_ts", some_u64(2)),
                    witness_field("credential_published_at_millis", Expr::U64(1)),
                    witness_field("credential_material_fingerprint", Expr::None),
                ],
            ),
            witness_input(
                "auth_machine",
                "ObserveCredentialFreshness",
                vec![
                    witness_field("now_ts", Expr::U64(1)),
                    witness_field("refresh_window_secs", Expr::U64(2)),
                ],
            ),
            witness_input("auth_machine", "BeginRefresh", vec![]),
            witness_input(
                "auth_machine",
                "CompleteRefresh",
                vec![
                    witness_field("new_expires_at", some_u64(2)),
                    witness_field("now_ts", Expr::U64(1)),
                    witness_field("credential_published_at_millis", Expr::U64(2)),
                ],
            ),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![CompositionWitnessState {
            machine: mi_id("auth_machine"),
            phase: Some(phase_id("Valid")),
            fields: vec![],
        }],
        expected_transitions: vec![
            witness_transition("auth_machine", "Acquire"),
            witness_transition(
                "auth_machine",
                "ObserveCredentialFreshnessExpiringFromValid",
            ),
            witness_transition("auth_machine", "BeginRefreshFromExpiring"),
            witness_transition("auth_machine", "CompleteRefresh"),
        ],
        expected_transition_order: vec![
            witness_transition_order(
                "auth_machine",
                "ObserveCredentialFreshnessExpiringFromValid",
                "auth_machine",
                "BeginRefreshFromExpiring",
            ),
            witness_transition_order(
                "auth_machine",
                "BeginRefreshFromExpiring",
                "auth_machine",
                "CompleteRefresh",
            ),
        ],
        state_limits: auth_witness_limits(5, 4),
    }
}

#[derive(Clone, Copy)]
enum OAuthFlowKind {
    Browser,
    Device,
}

/// Release with one outstanding OAuth flow drains it through the
/// `auth_release_oauth_flow_drain` handoff. BeginRelease emits the cancellation
/// obligation carrying the flow id; the auth-lease owner's expire feedback must
/// name a member of that obligation (`ObligationMember`), discharges only that
/// member, and only then does Release commit. Every owner choice completes:
/// the owner can only name the flow the obligation carries.
fn auth_release_drains_oauth_flow_witness(kind: OAuthFlowKind) -> CompositionWitness {
    let (name, admit_input, admit_transition, expire_transition, mut admit_fields) = match kind {
        OAuthFlowKind::Browser => (
            "release_drains_oauth_flow",
            "AdmitOAuthBrowserFlow",
            "AdmitOAuthBrowserFlowValid",
            "ExpireOAuthBrowserFlowValid",
            vec![witness_field("redirect_uri", Expr::String("uri_1".into()))],
        ),
        OAuthFlowKind::Device => (
            "release_drains_oauth_device_flow",
            "AdmitOAuthDeviceFlow",
            "AdmitOAuthDeviceFlowValid",
            "ExpireOAuthDeviceFlowValid",
            vec![],
        ),
    };
    admit_fields.extend([
        witness_field("flow_id", Expr::String("flow_1".into())),
        witness_field("provider", Expr::String("provider_1".into())),
        witness_field("expires_at_millis", Expr::U64(2)),
        witness_field("max_outstanding_flows", Expr::U64(1)),
        witness_field("observed_global_outstanding_flows", Expr::U64(0)),
    ]);
    CompositionWitness {
        name: witness_id(name),
        preload_inputs: vec![
            witness_input(
                "auth_machine",
                "Acquire",
                vec![
                    witness_field("expires_at_ts", some_u64(2)),
                    witness_field("credential_published_at_millis", Expr::U64(1)),
                    witness_field("credential_material_fingerprint", Expr::None),
                ],
            ),
            witness_input("auth_machine", admit_input, admit_fields),
            witness_input("auth_machine", "BeginRelease", vec![]),
            witness_input("auth_machine", "Release", vec![]),
        ],
        expected_routes: vec![],
        expected_scheduler_rules: vec![],
        expected_states: vec![CompositionWitnessState {
            machine: mi_id("auth_machine"),
            phase: Some(phase_id("Released")),
            fields: vec![],
        }],
        expected_transitions: vec![
            witness_transition("auth_machine", "Acquire"),
            witness_transition("auth_machine", admit_transition),
            witness_transition("auth_machine", "BeginReleaseDrainingOAuthFlowsValid"),
            witness_transition("auth_machine", expire_transition),
            witness_transition("auth_machine", "Release"),
        ],
        expected_transition_order: vec![
            witness_transition_order(
                "auth_machine",
                "BeginReleaseDrainingOAuthFlowsValid",
                "auth_machine",
                expire_transition,
            ),
            witness_transition_order("auth_machine", expire_transition, "auth_machine", "Release"),
        ],
        // The admitted flow lives in the OAuth membership set and maps until
        // the drain feedback removes it.
        state_limits: CompositionStateLimits {
            set_limit: 2,
            map_limit: 2,
            ..auth_witness_limits(7, 4)
        },
    }
}

fn default_ci_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 8,
        pending_input_limit: 8,
        pending_route_limit: 8,
        delivered_route_limit: 0,
        emitted_effect_limit: 0,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

fn job_terminal_witness_inputs() -> Vec<CompositionWitnessInput> {
    vec![
        witness_input(
            "job",
            "Submit",
            vec![
                witness_field("job_id", Expr::String("job_1".into())),
                witness_field(
                    "restart_class",
                    named_variant("DetachedJobRestartClass", "Adoptable"),
                ),
            ],
        ),
        witness_input(
            "job",
            "ClaimAttempt",
            vec![
                witness_field("attempt_id", Expr::String("attempt_1".into())),
                witness_field("worker_id", Expr::String("worker_1".into())),
                witness_field("claimed_at_ms", Expr::U64(1)),
                witness_field("lease_expires_at_ms", Expr::U64(2)),
                witness_field("runner_handle", Expr::String("runner_1".into())),
            ],
        ),
        witness_input(
            "job",
            "CompleteAttempt",
            vec![
                witness_field("attempt_id", Expr::String("attempt_1".into())),
                witness_field("fence", Expr::U64(1)),
                witness_field("completed_at_ms", Expr::U64(2)),
            ],
        ),
    ]
}

fn runtime_delivery_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 12,
        pending_input_limit: 8,
        pending_route_limit: 4,
        delivered_route_limit: 3,
        emitted_effect_limit: 6,
        seq_limit: 0,
        set_limit: 2,
        map_limit: 2,
    }
}

fn runtime_delivery_first_commit_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("runtime_delivery_first_commit"),
        preload_inputs: job_terminal_witness_inputs(),
        expected_routes: vec![
            route_id("job_terminal_enters_runtime_inbox"),
            route_id("runtime_delivery_commit_acknowledges_job_outbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("job", "SubmitQueued"),
            witness_transition("job", "ClaimQueued"),
            witness_transition("job", "CompleteRunningAttempt"),
            witness_transition("runtime_delivery", "CommitNewDelivery"),
            witness_transition("job", "ApplySucceededDelivery"),
        ],
        expected_transition_order: vec![],
        state_limits: runtime_delivery_witness_limits(),
    }
}

fn runtime_delivery_notification_commit_witness() -> CompositionWitness {
    CompositionWitness {
        name: witness_id("runtime_delivery_notification_commit"),
        preload_inputs: vec![
            witness_input(
                "job",
                "Submit",
                vec![
                    witness_field("job_id", Expr::String("job_1".into())),
                    witness_field(
                        "restart_class",
                        named_variant("DetachedJobRestartClass", "CheckpointResumable"),
                    ),
                ],
            ),
            witness_input(
                "job",
                "ClaimAttempt",
                vec![
                    witness_field("attempt_id", Expr::String("attempt_1".into())),
                    witness_field("worker_id", Expr::String("worker_1".into())),
                    witness_field("claimed_at_ms", Expr::U64(1)),
                    witness_field("lease_expires_at_ms", Expr::U64(2)),
                    witness_field("runner_handle", Expr::String("runner_1".into())),
                ],
            ),
            witness_input(
                "job",
                "EmitNotification",
                vec![
                    witness_field("attempt_id", Expr::String("attempt_1".into())),
                    witness_field("fence", Expr::U64(1)),
                    witness_field("notification_id", Expr::String("notification_1".into())),
                    witness_field("idempotency_key", Expr::String("key_1".into())),
                    witness_field(
                        "runtime_delivery_id",
                        Expr::String("job_1:notification:notification_1".into()),
                    ),
                    witness_field("observed_at_ms", Expr::U64(2)),
                ],
            ),
        ],
        expected_routes: vec![
            route_id("job_notification_enters_runtime_inbox"),
            route_id("runtime_delivery_commit_acknowledges_job_outbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("job", "SubmitQueued"),
            witness_transition("job", "ClaimQueued"),
            witness_transition("job", "EmitRunningNotification"),
            witness_transition("runtime_delivery", "CommitNewDelivery"),
            witness_transition("job", "ApplyRunningNotificationDelivery"),
        ],
        expected_transition_order: vec![],
        state_limits: runtime_delivery_witness_limits(),
    }
}

fn runtime_delivery_crash_retry_reuse_witness() -> CompositionWitness {
    let mut preload_inputs = job_terminal_witness_inputs();
    // Crash after the runtime commit but before the job acknowledgement: the
    // retry re-submits the same terminal delivery, keyed exactly as
    // `job_terminal_enters_runtime_inbox` keys it.
    preload_inputs.push(witness_input(
        "runtime_delivery",
        "CommitDelivery",
        vec![
            witness_field("delivery_id", Expr::String("terminal".into())),
            witness_field("source_sequence", Expr::U64(1)),
        ],
    ));
    CompositionWitness {
        name: witness_id("runtime_delivery_crash_retry_reuse"),
        preload_inputs,
        expected_routes: vec![
            route_id("job_terminal_enters_runtime_inbox"),
            route_id("runtime_delivery_reuse_acknowledges_job_outbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions: vec![
            witness_transition("runtime_delivery", "CommitNewDelivery"),
            witness_transition("job", "SubmitQueued"),
            witness_transition("job", "ClaimQueued"),
            witness_transition("job", "CompleteRunningAttempt"),
            witness_transition("runtime_delivery", "ReuseCommittedDelivery"),
            witness_transition("job", "ApplySucceededDelivery"),
        ],
        expected_transition_order: vec![],
        state_limits: runtime_delivery_witness_limits(),
    }
}

fn runtime_delivery_input(
    input: &str,
    fields: Vec<CompositionWitnessField>,
) -> CompositionWitnessInput {
    witness_input("runtime_delivery", input, fields)
}

fn runtime_delivery_ack_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 30,
        pending_input_limit: 8,
        pending_route_limit: 4,
        delivered_route_limit: 6,
        emitted_effect_limit: 16,
        seq_limit: 0,
        set_limit: 2,
        map_limit: 2,
    }
}

fn runtime_delivery_two_commit_inputs() -> Vec<CompositionWitnessInput> {
    vec![
        witness_input(
            "job",
            "Submit",
            vec![
                witness_field("job_id", Expr::String("job_1".into())),
                witness_field(
                    "restart_class",
                    named_variant("DetachedJobRestartClass", "CheckpointResumable"),
                ),
            ],
        ),
        witness_input(
            "job",
            "ClaimAttempt",
            vec![
                witness_field("attempt_id", Expr::String("attempt_1".into())),
                witness_field("worker_id", Expr::String("worker_1".into())),
                witness_field("claimed_at_ms", Expr::U64(1)),
                witness_field("lease_expires_at_ms", Expr::U64(2)),
                witness_field("runner_handle", Expr::String("runner_1".into())),
            ],
        ),
        witness_input(
            "job",
            "EmitNotification",
            vec![
                witness_field("attempt_id", Expr::String("attempt_1".into())),
                witness_field("fence", Expr::U64(1)),
                witness_field("notification_id", Expr::String("notification_1".into())),
                witness_field("idempotency_key", Expr::String("key_1".into())),
                witness_field(
                    "runtime_delivery_id",
                    Expr::String(RUNTIME_DELIVERY_NOTIFICATION_ID.into()),
                ),
                witness_field("observed_at_ms", Expr::U64(2)),
            ],
        ),
        witness_input(
            "job",
            "CompleteAttempt",
            vec![
                witness_field("attempt_id", Expr::String("attempt_1".into())),
                witness_field("fence", Expr::U64(1)),
                witness_field("completed_at_ms", Expr::U64(2)),
            ],
        ),
    ]
}

const RUNTIME_DELIVERY_NOTIFICATION_ID: &str = "job_1:notification:notification_1";
/// `job_notification_enters_runtime_inbox` keys the runtime delivery by the
/// notification id.
const RUNTIME_DELIVERY_NOTIFICATION_KEY: &str = "notification_1";

fn runtime_delivery_ack(
    input: &str,
    delivery_id: &str,
    delivery_sequence: u64,
) -> CompositionWitnessInput {
    runtime_delivery_input(
        input,
        vec![
            witness_field("delivery_id", Expr::String(delivery_id.into())),
            witness_field("delivery_sequence", Expr::U64(delivery_sequence)),
        ],
    )
}

fn runtime_delivery_two_commit_transitions() -> Vec<CompositionWitnessTransition> {
    vec![
        witness_transition("job", "SubmitQueued"),
        witness_transition("job", "ClaimQueued"),
        witness_transition("job", "EmitRunningNotification"),
        witness_transition("job", "CompleteRunningAttempt"),
        witness_transition("runtime_delivery", "CommitNewDelivery"),
        witness_transition("job", "ApplyRunningNotificationDelivery"),
        witness_transition("job", "ApplySucceededDelivery"),
    ]
}

fn runtime_delivery_order(earlier: &str, later: &str) -> CompositionWitnessTransitionOrder {
    CompositionWitnessTransitionOrder {
        earlier: witness_transition("runtime_delivery", earlier),
        later: witness_transition("runtime_delivery", later),
    }
}

fn runtime_delivery_cursor_at(cursor: u64) -> CompositionWitnessState {
    CompositionWitnessState {
        machine: mi_id("runtime_delivery"),
        phase: None,
        fields: vec![witness_field("applied_cursor", Expr::U64(cursor))],
    }
}

/// Two committed deliveries acknowledged out of order through every
/// acknowledgement arm: the second is acknowledged ahead of the cursor and
/// parked, a prefix advance with nothing parked at the cursor is a typed
/// no-op (so an advance that ignores containment fails the witness), the
/// first is acknowledged at the cursor, the prefix advance
/// carries the cursor over the parked one, and a late acknowledgement of the
/// first observes it already applied. Witness expectations hold on every
/// behavior that completes the script, so a guard that lets one
/// acknowledgement take a second arm fails the witness.
fn runtime_delivery_out_of_order_acknowledgement_witness() -> CompositionWitness {
    let mut preload_inputs = runtime_delivery_two_commit_inputs();
    preload_inputs.extend([
        runtime_delivery_ack("AcknowledgeDelivery", "terminal", 2),
        runtime_delivery_input("AdvanceAcknowledgedPrefix", vec![]),
        runtime_delivery_ack("AcknowledgeDelivery", RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
        runtime_delivery_input("AdvanceAcknowledgedPrefix", vec![]),
        runtime_delivery_ack("AcknowledgeDelivery", RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
    ]);
    let mut expected_transitions = runtime_delivery_two_commit_transitions();
    expected_transitions.extend([
        witness_transition("runtime_delivery", "AcknowledgeAheadOfCursor"),
        witness_transition("runtime_delivery", "AdvanceAcknowledgedPrefixNothingParked"),
        witness_transition("runtime_delivery", "AcknowledgeNextDelivery"),
        witness_transition("runtime_delivery", "AdvanceOverAcknowledgedDelivery"),
        witness_transition("runtime_delivery", "ObserveAlreadyAppliedAcknowledgement"),
    ]);
    CompositionWitness {
        name: witness_id("runtime_delivery_out_of_order_acknowledgement"),
        preload_inputs,
        expected_routes: vec![
            route_id("job_notification_enters_runtime_inbox"),
            route_id("job_terminal_enters_runtime_inbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![runtime_delivery_cursor_at(2)],
        expected_transitions,
        expected_transition_order: vec![
            runtime_delivery_order(
                "AcknowledgeAheadOfCursor",
                "AdvanceAcknowledgedPrefixNothingParked",
            ),
            runtime_delivery_order(
                "AdvanceAcknowledgedPrefixNothingParked",
                "AcknowledgeNextDelivery",
            ),
            runtime_delivery_order("AcknowledgeNextDelivery", "AdvanceOverAcknowledgedDelivery"),
            runtime_delivery_order(
                "AdvanceOverAcknowledgedDelivery",
                "ObserveAlreadyAppliedAcknowledgement",
            ),
        ],
        state_limits: runtime_delivery_ack_witness_limits(),
    }
}

/// A delivery acknowledged ahead of the cursor and then applied in order is
/// no longer pending: applying it removes it from the acknowledged set.
fn runtime_delivery_apply_after_ahead_acknowledgement_witness() -> CompositionWitness {
    let mut preload_inputs = runtime_delivery_two_commit_inputs();
    preload_inputs.extend([
        runtime_delivery_ack("AcknowledgeDelivery", "terminal", 2),
        runtime_delivery_ack("MarkDeliveryApplied", RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
        runtime_delivery_ack("MarkDeliveryApplied", "terminal", 2),
    ]);
    let mut expected_transitions = runtime_delivery_two_commit_transitions();
    expected_transitions.extend([
        witness_transition("runtime_delivery", "AcknowledgeAheadOfCursor"),
        witness_transition("runtime_delivery", "ApplyNextDelivery"),
    ]);
    CompositionWitness {
        name: witness_id("runtime_delivery_apply_after_ahead_acknowledgement"),
        preload_inputs,
        expected_routes: vec![
            route_id("job_notification_enters_runtime_inbox"),
            route_id("job_terminal_enters_runtime_inbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![runtime_delivery_cursor_at(2)],
        expected_transitions,
        expected_transition_order: vec![runtime_delivery_order(
            "AcknowledgeAheadOfCursor",
            "ApplyNextDelivery",
        )],
        state_limits: runtime_delivery_ack_witness_limits(),
    }
}

fn runtime_delivery_classify(delivery_id: &str) -> CompositionWitnessInput {
    runtime_delivery_input(
        "ClassifyDeliveryStatus",
        vec![witness_field(
            "delivery_id",
            Expr::String(delivery_id.into()),
        )],
    )
}

fn runtime_delivery_status_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 40,
        pending_input_limit: 12,
        pending_route_limit: 4,
        delivered_route_limit: 6,
        emitted_effect_limit: 24,
        seq_limit: 0,
        set_limit: 2,
        map_limit: 2,
    }
}

/// Every `ClassifyDeliveryStatus` verdict, and the source-sequence conflict,
/// on the two-commit script. Classification is total, so each read is queued
/// behind an input that only completes in the state it reads: the ahead
/// acknowledgement of the terminal waits for both commits, and applying the
/// notification waits for its commit. An id that is never committed is
/// `NotCommitted` wherever it runs. A guard that lets one read take a second
/// arm fails the witness. A conflict that creates a row cannot happen
/// (`CommitNew` refuses a committed id); a conflict that rewrites the stored
/// source sequence is invisible here, because witness expectations cannot name
/// a map value, and is refused by the read-only pin in
/// `tests/delivery_status_classification_totality.rs`.
fn runtime_delivery_status_classification_witness() -> CompositionWitness {
    let mut preload_inputs = runtime_delivery_two_commit_inputs();
    preload_inputs.extend([
        runtime_delivery_classify("never_committed"),
        runtime_delivery_ack("AcknowledgeDelivery", "terminal", 2),
        runtime_delivery_classify(RUNTIME_DELIVERY_NOTIFICATION_KEY),
        runtime_delivery_classify("terminal"),
        runtime_delivery_input(
            "CommitDelivery",
            vec![
                witness_field("delivery_id", Expr::String("terminal".into())),
                witness_field("source_sequence", Expr::U64(7)),
            ],
        ),
        runtime_delivery_ack("MarkDeliveryApplied", RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
        runtime_delivery_classify(RUNTIME_DELIVERY_NOTIFICATION_KEY),
        runtime_delivery_input("AdvanceAcknowledgedPrefix", vec![]),
        runtime_delivery_classify("terminal"),
    ]);
    let mut expected_transitions = runtime_delivery_two_commit_transitions();
    expected_transitions.extend([
        witness_transition("runtime_delivery", "ClassifyNotCommitted"),
        witness_transition("runtime_delivery", "AcknowledgeAheadOfCursor"),
        witness_transition("runtime_delivery", "ClassifyPending"),
        witness_transition("runtime_delivery", "ClassifyAcknowledgedAhead"),
        witness_transition("runtime_delivery", "RejectSourceSequenceConflict"),
        witness_transition("runtime_delivery", "ApplyNextDelivery"),
        witness_transition("runtime_delivery", "ClassifyApplied"),
        witness_transition("runtime_delivery", "AdvanceOverAcknowledgedDelivery"),
    ]);
    CompositionWitness {
        name: witness_id("runtime_delivery_status_classification"),
        preload_inputs,
        expected_routes: vec![
            route_id("job_notification_enters_runtime_inbox"),
            route_id("job_terminal_enters_runtime_inbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![runtime_delivery_cursor_at(2)],
        expected_transitions,
        expected_transition_order: vec![
            runtime_delivery_order("AcknowledgeAheadOfCursor", "ClassifyPending"),
            runtime_delivery_order("ClassifyPending", "ClassifyAcknowledgedAhead"),
            runtime_delivery_order("ClassifyAcknowledgedAhead", "RejectSourceSequenceConflict"),
            runtime_delivery_order("RejectSourceSequenceConflict", "ApplyNextDelivery"),
            runtime_delivery_order("ApplyNextDelivery", "ClassifyApplied"),
            runtime_delivery_order("ApplyNextDelivery", "AdvanceOverAcknowledgedDelivery"),
        ],
        state_limits: runtime_delivery_status_witness_limits(),
    }
}

fn runtime_delivery_refuse(delivery_id: &str, delivery_sequence: u64) -> CompositionWitnessInput {
    runtime_delivery_input(
        "SettleRefusedDelivery",
        vec![
            witness_field("delivery_id", Expr::String(delivery_id.into())),
            witness_field("delivery_sequence", Expr::U64(delivery_sequence)),
            witness_field(
                "reason",
                named_variant("DeliveryRefusalReason", "NoAdmissibleWorkBinding"),
            ),
        ],
    )
}

/// A refused row never wedges the ordered inbox: the first delivery is
/// settled as refused at the cursor, the next one then applies in order, a
/// repeated refusal observes the settlement without changing anything, and
/// classification reads the first as `Refused` and the second as `Applied`.
/// Refusal waits for the first commit and the application waits for the
/// cursor to pass the refused row, so a refusal that left the cursor behind
/// (or an application that skipped it) deadlocks the witness.
fn runtime_delivery_refused_then_applied_witness() -> CompositionWitness {
    let mut preload_inputs = runtime_delivery_two_commit_inputs();
    preload_inputs.extend([
        runtime_delivery_refuse(RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
        runtime_delivery_ack("MarkDeliveryApplied", "terminal", 2),
        runtime_delivery_refuse(RUNTIME_DELIVERY_NOTIFICATION_KEY, 1),
        runtime_delivery_classify(RUNTIME_DELIVERY_NOTIFICATION_KEY),
        runtime_delivery_classify("terminal"),
    ]);
    let mut expected_transitions = runtime_delivery_two_commit_transitions();
    expected_transitions.extend([
        witness_transition("runtime_delivery", "SettleRefusedDeliveryAtCursor"),
        witness_transition("runtime_delivery", "ApplyNextDelivery"),
        witness_transition("runtime_delivery", "ObserveAlreadyRefusedDelivery"),
        witness_transition("runtime_delivery", "ClassifyRefused"),
        witness_transition("runtime_delivery", "ClassifyApplied"),
    ]);
    CompositionWitness {
        name: witness_id("runtime_delivery_refused_then_applied"),
        preload_inputs,
        expected_routes: vec![
            route_id("job_notification_enters_runtime_inbox"),
            route_id("job_terminal_enters_runtime_inbox"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![runtime_delivery_cursor_at(2)],
        expected_transitions,
        expected_transition_order: vec![
            runtime_delivery_order("SettleRefusedDeliveryAtCursor", "ApplyNextDelivery"),
            runtime_delivery_order("ApplyNextDelivery", "ObserveAlreadyRefusedDelivery"),
            runtime_delivery_order("ObserveAlreadyRefusedDelivery", "ClassifyRefused"),
            runtime_delivery_order("ClassifyRefused", "ClassifyApplied"),
        ],
        state_limits: runtime_delivery_status_witness_limits(),
    }
}

fn meerkat_mob_seam_witness_limits(
    step_limit: u32,
    delivered_route_limit: u32,
    emitted_effect_limit: u32,
) -> CompositionStateLimits {
    CompositionStateLimits {
        // step_limit is the per-witness model_step_count cap (injects +
        // transition firings + route deliveries). The machine-driven spawn phase
        // ladder adds 1 preload inject (BeginSpawnExec, before CommitSpawnMembership)
        // and 1 transition firing (BeginSpawnExecFresh) over the old single Spawn.
        step_limit,
        pending_input_limit: 5,
        pending_route_limit: 1,
        delivered_route_limit,
        emitted_effect_limit,
        seq_limit: 1,
        set_limit: 8,
        map_limit: 2,
    }
}

fn schedule_supersede_route_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 3,
        pending_input_limit: 2,
        pending_route_limit: 1,
        delivered_route_limit: 1,
        emitted_effect_limit: 2,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

fn adaptive_mob_ci_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 1,
        pending_input_limit: 2,
        pending_route_limit: 1,
        delivered_route_limit: 1,
        emitted_effect_limit: 1,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

/// Host composition for the `ops_barrier_satisfaction` handoff protocol.
///
/// The producer is the canonical `MeerkatMachine` which declares
/// `WaitAllSatisfied { wait_request_id, run_id, operation_ids }` as a
/// local-disposition effect. The realizing owner — the runtime's ops
/// lifecycle shell — observes the barrier closure and feeds back
/// through the `OpsBarrierSatisfied { run_id, operation_ids }` input; the
/// `HandleBridge` mode routes the same payload through
/// `TurnStateHandle::ops_barrier_satisfied` for runtime-backed sessions.
///
/// Modes: primary `ShellBridge` (accept + authority.apply submitters),
/// secondary `HandleBridge` (handle-driven submitter suffixed `_handle`).
fn mob_bundle_composition() -> CompositionSchema {
    // Handle method takes `run_id: RunId` and
    // `operation_ids: BTreeSet<OperationId>` — the obligation field is
    // `Set<OperationId>` which renders as `Vec<OperationId>`. The accessor
    // consumes the obligation vector into the handle's typed set.
    let mut handle_accessors = BTreeMap::new();
    handle_accessors.insert(fld_id("operation_ids"), ".into_iter().collect()".into());

    CompositionSchema {
        name: comp_id("mob_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("meerkat"),
            machine_name: mach_id("MeerkatMachine"),
            actor: act_id("meerkat_kernel"),
        }],
        actors: vec![machine_actor("meerkat_kernel"), owner_actor("ops_lifecycle_owner")],
        handoff_protocols: vec![EffectHandoffProtocol {
            name: protocol_id("ops_barrier_satisfaction"),
            producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("WaitAllSatisfied"),
                realizing_actor: act_id("ops_lifecycle_owner"),
                correlation_fields: vec![fld_id("run_id"), fld_id("operation_ids")],
            obligation_fields: vec![fld_id("run_id"), fld_id("operation_ids")],
                allowed_feedback_inputs: vec![FeedbackInputRef {
                    machine_instance: mi_id("meerkat"),
                    input_variant: iv_id("OpsBarrierSatisfied"),
                    field_bindings: vec![
                        FeedbackFieldBinding {
                            input_field: fld_id("run_id"),
                            source: FeedbackFieldSource::ObligationField(fld_id("run_id")),
                        },
                        FeedbackFieldBinding {
                            input_field: fld_id("operation_ids"),
                            source: FeedbackFieldSource::ObligationField(fld_id("operation_ids")),
                        },
                    ],
                }],
            closure_policy: ClosurePolicy::AckRequired,
            liveness_annotation: Some(
                "eventual feedback under task-scheduling fairness".into(),
            ),
            comms_trust_authority: None,
            durable_marker: None,
            teardown: None,
            rust: ProtocolRustBinding {
                module_path: "crates/meerkat-core/src/generated/protocol_ops_barrier_satisfaction.rs"
                    .into(),
                // Primary mode: HandleBridge. The obligation is built
                // from the shell-owned `WaitAllSatisfied` struct via the
                // shared `accept_<effect>` emission; feedback flows
                // through the `TurnStateHandle::ops_barrier_satisfied`
                // trait method. The canonical `MeerkatMachine`
                // declares the handoff protocol directly; the shell
                // struct is the source projection consumed by the
                // generated helper.
                generation_mode: ProtocolGenerationMode::HandleBridge,
                required_imports: vec![
                    "use crate::handles::{DslTransitionError, TurnStateHandle};".into(),
                    "use crate::{OperationId, RunId};".into(),
                ],
                authority_type_path: None,
                mutator_trait_path: None,
                input_enum_path: None,
                effect_enum_path: None,
                transition_type_path: None,
                error_type_path: None,
                executor_trigger_input_variant: None,
                bridge_source_type_path: None,
                helper_return_shape: ProtocolHelperReturnShape::Obligations,
                handle_trait_path: Some("meerkat_core::handles::TurnStateHandle".into()),
                handle_feedback_bindings: vec![HandleBridgeFeedbackBinding {
                    input_variant: iv_id("OpsBarrierSatisfied"),
                    method_name: "ops_barrier_satisfied".into(),
                    arg_accessors: handle_accessors,
                    forwarded_fields: Some(vec![fld_id("run_id"), fld_id("operation_ids")]),
                }],
                input_payload_module_path: None,
                additional_modes: vec![],
            },
        }],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![CompositionInvariant {
            name: "ops_barrier_satisfaction_protocol_covered".into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("WaitAllSatisfied"),
                protocol_name: protocol_id("ops_barrier_satisfaction"),
            },
            statement: "wait-all barrier satisfaction crosses from the ops lifecycle owner back into turn-state authority only through the explicit `ops_barrier_satisfaction` protocol".into(),
            references_machines: vec![mi_id("meerkat")],
            references_actors: vec![act_id("meerkat_kernel"), act_id("ops_lifecycle_owner")],
        }],
        witnesses: vec![witness("ops_barrier_close_round_trip", &[])],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// Host composition for the `surface_completion` and
/// `surface_snapshot_alignment` handoff protocols.
///
/// Both protocols' producer-side effects are emitted from the canonical
/// `MeerkatMachine` surface-boundary effect set and consumed through the
/// runtime's hand-written `ExternalToolSurfaceAuthority` effect enum.
/// The schema keeps those field names and typed atoms in parity so the
/// generated helper remains a checked boundary rather than an ad-hoc
/// shell convention.
///
/// - `surface_completion` — EffectExtractor (scans `ExternalToolSurfaceEffect`
///   for `ScheduleSurfaceCompletion` variants) + HandleBridge
///   (`mark_pending_succeeded` / `mark_pending_failed` on
///   `ExternalToolSurfaceHandle`). No authority submitter is emitted —
///   feedback flows through the handle.
/// - `surface_snapshot_alignment` — EffectExtractor + HandleBridge
///   (`snapshot_aligned`). Same shape, single field.
fn external_tool_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("external_tool_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("meerkat"),
            machine_name: mach_id("MeerkatMachine"),
            actor: act_id("meerkat_kernel"),
        }],
        actors: vec![machine_actor("meerkat_kernel"), owner_actor("surface_host_owner")],
        handoff_protocols: vec![
            // Protocol 1: surface_completion — dual-mode emission
            // (EffectExtractor + HandleBridge).
            EffectHandoffProtocol {
                name: protocol_id("surface_completion"),
                producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("ScheduleSurfaceCompletion"),
                realizing_actor: act_id("surface_host_owner"),
                correlation_fields: vec![
                    fld_id("surface_id"),
                    fld_id("pending_task_sequence"),
                ],
                obligation_fields: vec![
                    fld_id("surface_id"),
                    fld_id("operation"),
                    fld_id("pending_task_sequence"),
                    fld_id("staged_intent_sequence"),
                    fld_id("applied_at_turn"),
                ],
                allowed_feedback_inputs: vec![
                    FeedbackInputRef {
                        machine_instance: mi_id("meerkat"),
                        input_variant: iv_id("SurfaceMarkPendingSucceeded"),
                        field_bindings: vec![
                            FeedbackFieldBinding {
                                input_field: fld_id("surface_id"),
                                source: FeedbackFieldSource::ObligationField(fld_id("surface_id")),
                            },
                            FeedbackFieldBinding {
                                input_field: fld_id("pending_task_sequence"),
                                source: FeedbackFieldSource::ObligationField(fld_id("pending_task_sequence")),
                            },
                            FeedbackFieldBinding {
                                input_field: fld_id("staged_intent_sequence"),
                                source: FeedbackFieldSource::ObligationField(fld_id("staged_intent_sequence")),
                            },
                        ],
                    },
                    FeedbackInputRef {
                        machine_instance: mi_id("meerkat"),
                        input_variant: iv_id("SurfaceMarkPendingFailed"),
                        field_bindings: vec![
                            FeedbackFieldBinding {
                                input_field: fld_id("surface_id"),
                                source: FeedbackFieldSource::ObligationField(fld_id("surface_id")),
                            },
                            FeedbackFieldBinding {
                                input_field: fld_id("pending_task_sequence"),
                                source: FeedbackFieldSource::ObligationField(fld_id("pending_task_sequence")),
                            },
                            FeedbackFieldBinding {
                                input_field: fld_id("staged_intent_sequence"),
                                source: FeedbackFieldSource::ObligationField(fld_id("staged_intent_sequence")),
                            },
                            FeedbackFieldBinding {
                                input_field: fld_id("cause"),
                                source: FeedbackFieldSource::OwnerContext("cause".into()),
                            },
                        ],
                    },
                ],
                closure_policy: ClosurePolicy::AckRequired,
                liveness_annotation: Some(
                    "eventual feedback under surface connection liveness".into(),
                ),
                comms_trust_authority: None,
                durable_marker: None,
                teardown: None,
                rust: ProtocolRustBinding {
                    module_path: "crates/meerkat-mcp/src/generated/protocol_surface_completion.rs".into(),
                    generation_mode: ProtocolGenerationMode::EffectExtractor,
                    required_imports: vec![
                        "use meerkat_core::handles::{DslTransitionError, ExternalToolSurfaceEffect, ExternalToolSurfaceHandle};".into(),
                        "use meerkat_core::tool_scope::{ExternalToolSurfaceDeltaOperation, ExternalToolSurfaceFailureCause};".into(),
                    ],
                    // No authority submitters; feedback flows through the
                    // handle only. EffectExtractor emits `extract_obligations`
                    // only (no authority.apply submitter).
                    authority_type_path: None,
                    mutator_trait_path: None,
                    input_enum_path: None,
                    effect_enum_path: Some(
                        "meerkat_core::handles::ExternalToolSurfaceEffect".into(),
                    ),
                    transition_type_path: None,
                    error_type_path: None,
                    executor_trigger_input_variant: None,
                    bridge_source_type_path: None,
                    helper_return_shape: ProtocolHelperReturnShape::Obligations,
                    handle_trait_path: Some(
                        "meerkat_core::handles::ExternalToolSurfaceHandle".into(),
                    ),
                    handle_feedback_bindings: vec![
                        HandleBridgeFeedbackBinding {
                            input_variant: iv_id("SurfaceMarkPendingSucceeded"),
                            method_name: "mark_pending_succeeded".into(),
                            arg_accessors: BTreeMap::new(),
                            forwarded_fields: Some(vec![
                                fld_id("surface_id"),
                                fld_id("pending_task_sequence"),
                                fld_id("staged_intent_sequence"),
                            ]),
                        },
                        HandleBridgeFeedbackBinding {
                            input_variant: iv_id("SurfaceMarkPendingFailed"),
                            method_name: "mark_pending_failed".into(),
                            arg_accessors: BTreeMap::new(),
                            forwarded_fields: Some(vec![
                                fld_id("surface_id"),
                                fld_id("pending_task_sequence"),
                                fld_id("staged_intent_sequence"),
                                fld_id("cause"),
                            ]),
                        },
                    ],
                    input_payload_module_path: None,
                    additional_modes: vec![ProtocolGenerationMode::HandleBridge],
                },
            },
            // Protocol 2: surface_snapshot_alignment — dual-mode.
            EffectHandoffProtocol {
                name: protocol_id("surface_snapshot_alignment"),
                producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("RefreshVisibleSurfaceSet"),
                realizing_actor: act_id("surface_host_owner"),
                correlation_fields: vec![fld_id("snapshot_epoch")],
                obligation_fields: vec![fld_id("snapshot_epoch")],
                allowed_feedback_inputs: vec![FeedbackInputRef {
                    machine_instance: mi_id("meerkat"),
                    input_variant: iv_id("SurfaceSnapshotAligned"),
                    field_bindings: vec![FeedbackFieldBinding {
                        input_field: fld_id("epoch"),
                        source: FeedbackFieldSource::ObligationField(fld_id("snapshot_epoch")),
                    }],
                }],
                closure_policy: ClosurePolicy::AckRequired,
                liveness_annotation: Some(
                    "eventual snapshot acknowledgement under surface host liveness".into(),
                ),
                comms_trust_authority: None,
                durable_marker: None,
                teardown: None,
                rust: ProtocolRustBinding {
                    module_path:
                        "crates/meerkat-mcp/src/generated/protocol_surface_snapshot_alignment.rs".into(),
                    generation_mode: ProtocolGenerationMode::EffectExtractor,
                    required_imports: vec![
                        "use meerkat_core::handles::{DslTransitionError, ExternalToolSurfaceEffect, ExternalToolSurfaceHandle};".into(),
                    ],
                    authority_type_path: None,
                    mutator_trait_path: None,
                    input_enum_path: None,
                    effect_enum_path: Some(
                        "meerkat_core::handles::ExternalToolSurfaceEffect".into(),
                    ),
                    transition_type_path: None,
                    error_type_path: None,
                    executor_trigger_input_variant: None,
                    bridge_source_type_path: None,
                    helper_return_shape: ProtocolHelperReturnShape::Obligations,
                    handle_trait_path: Some(
                        "meerkat_core::handles::ExternalToolSurfaceHandle".into(),
                    ),
                    handle_feedback_bindings: vec![HandleBridgeFeedbackBinding {
                        input_variant: iv_id("SurfaceSnapshotAligned"),
                        method_name: "snapshot_aligned".into(),
                        arg_accessors: BTreeMap::new(),
                        forwarded_fields: Some(vec![fld_id("snapshot_epoch")]),
                    }],
                    input_payload_module_path: None,
                    additional_modes: vec![ProtocolGenerationMode::HandleBridge],
                },
            },
        ],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "surface_completion_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("meerkat"),
                    effect_variant: ev_id("ScheduleSurfaceCompletion"),
                    protocol_name: protocol_id("surface_completion"),
                },
                statement:
                    "pending-op completion on a tool surface is returned to the authority only through the explicit `surface_completion` protocol"
                        .into(),
                references_machines: vec![mi_id("meerkat")],
                references_actors: vec![act_id("meerkat_kernel"), act_id("surface_host_owner")],
            },
            CompositionInvariant {
                name: "surface_snapshot_alignment_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("meerkat"),
                    effect_variant: ev_id("RefreshVisibleSurfaceSet"),
                    protocol_name: protocol_id("surface_snapshot_alignment"),
                },
                statement:
                    "visible-set refresh acknowledgement crosses back through the explicit `surface_snapshot_alignment` protocol rather than ad-hoc polling"
                        .into(),
                references_machines: vec![mi_id("meerkat")],
                references_actors: vec![act_id("meerkat_kernel"), act_id("surface_host_owner")],
            },
        ],
        witnesses: vec![
            witness("surface_completion_round_trip", &[]),
            witness("surface_snapshot_alignment_round_trip", &[]),
        ],
        deep_domain_cardinality: 3,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

fn owner_actor(name: &str) -> ActorSchema {
    ActorSchema {
        name: act_id(name),
        kind: ActorKind::Owner,
    }
}

/// Host composition for comms trust projection mutation obligations.
///
/// The MeerkatMachine and MobMachine own the semantic peer/trust facts. These
/// protocols turn their emitted effects into typed obligations consumed by the
/// runtime/mob comms owners; the owners may only mutate the comms projection by
/// carrying one of these obligations through generated protocol helpers.
fn comms_trust_bundle_composition() -> CompositionSchema {
    let member_wiring_imports = [
        "use crate::machines::mob_machine::{AgentIdentity, MemberPeerEndpoint, MobMachineAuthority, MobMachineEffect, MobMachineTransition, MobPhase, PeerId, WiringEdge};",
    ];
    let member_imports = [
        "use crate::machines::mob_machine::{MemberPeerEndpoint, MobMachineEffect, MobMachineTransition, PeerId, WiringEdge};",
    ];
    let member_overlay_imports = [
        "use crate::machines::mob_machine::{AgentIdentity, MemberPeerEndpoint, MobMachineEffect, MobMachineTransition, PeerId};",
    ];
    let external_imports = [
        "use crate::machines::mob_machine::{ExternalPeerEdge, MobMachineEffect, MobMachineTransition, PeerId};",
    ];
    let reciprocal_imports = [
        "use crate::machines::mob_machine::{ExternalPeerEdge, ExternalPeerKey, MemberPeerEndpoint, MobMachineEffect, MobMachineTransition, PeerId};",
    ];
    let reciprocal_removal_imports = [
        "use crate::machines::mob_machine::{ExternalPeerEdge, ExternalPeerKey, MobMachineEffect, MobMachineTransition, PeerId};",
    ];
    CompositionSchema {
        name: comp_id("comms_trust_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("meerkat"),
                machine_name: mach_id("MeerkatMachine"),
                actor: act_id("meerkat_kernel"),
            },
            MachineInstance {
                instance_id: mi_id("mob"),
                machine_name: mach_id("MobMachine"),
                actor: act_id("mob_kernel"),
            },
        ],
        actors: vec![
            machine_actor("meerkat_kernel"),
            machine_actor("mob_kernel"),
            owner_actor("comms_trust_reconcile_owner"),
            owner_actor("mob_comms_trust_owner"),
        ],
        handoff_protocols: vec![
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "comms_trust_reconcile",
                producer_instance: "meerkat",
                effect_variant: "CommsTrustReconcileRequested",
                realizing_actor: "comms_trust_reconcile_owner",
                source_kind: CommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                row_owner_kind: None,
                allowed_operations: &[
                    CommsTrustAuthorityOperation::PublicAdd,
                    CommsTrustAuthorityOperation::PublicRemove,
                ],
                obligation_fields: &[
                    "local_endpoint",
                    "peer_projection_epoch",
                    "direct_peer_endpoints",
                    "mob_overlay_peer_endpoints",
                ],
                module_path: "crates/meerkat-runtime/src/generated/protocol_comms_trust_reconcile.rs",
                required_imports: &[
                    "use crate::meerkat_machine::dsl::{MeerkatMachineEffect, MeerkatMachineTransition, PeerEndpoint};",
                ],
                effect_enum_path: "crate::meerkat_machine::dsl::MeerkatMachineEffect",
                transition_type_path: "crate::meerkat_machine::dsl::MeerkatMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_member_trust_wiring",
                producer_instance: "mob",
                effect_variant: "MemberTrustWiringRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring,
                row_owner_kind: None,
                allowed_operations: &[CommsTrustAuthorityOperation::PublicAdd],
                obligation_fields: &[
                    "edge",
                    "a_peer_id",
                    "b_peer_id",
                    "a_endpoint",
                    "b_endpoint",
                    "epoch",
                ],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_member_trust_wiring.rs",
                required_imports: &member_wiring_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_member_trust_unwiring",
                producer_instance: "mob",
                effect_variant: "MemberTrustUnwiringRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineMemberTrustUnwiring,
                row_owner_kind: Some(CommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring),
                allowed_operations: &[CommsTrustAuthorityOperation::PublicRemove],
                obligation_fields: &["edge", "a_peer_id", "b_peer_id", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_member_trust_unwiring.rs",
                required_imports: &member_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            EffectHandoffProtocol {
                name: protocol_id("mob_member_peer_overlay"),
                producer_instance: mi_id("mob"),
                effect_variant: ev_id("MemberPeerOverlayAuthorized"),
                realizing_actor: act_id("mob_comms_trust_owner"),
                correlation_fields: vec![
                    fld_id("agent_identity"),
                    fld_id("peer_id"),
                    fld_id("epoch"),
                ],
                obligation_fields: vec![
                    fld_id("agent_identity"),
                    fld_id("peer_id"),
                    fld_id("peer_overlay_endpoints"),
                    fld_id("epoch"),
                ],
                allowed_feedback_inputs: vec![],
                closure_policy: ClosurePolicy::PublicationOnly,
                liveness_annotation: Some(
                    "generated MobMachine peer overlay publication is consumed by the bridge owner before MeerkatMachine peer projection reconciliation"
                        .into(),
                ),
                comms_trust_authority: None,
                durable_marker: None,
                teardown: None,
                rust: effect_extractor_rust_binding(
                    "crates/meerkat-mob/src/generated/protocol_mob_member_peer_overlay.rs",
                    &member_overlay_imports,
                    "crate::machines::mob_machine::MobMachineEffect",
                    "crate::machines::mob_machine::MobMachineTransition",
                ),
            },
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_external_peer_trust_wiring",
                producer_instance: "mob",
                effect_variant: "ExternalPeerTrustWiringRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                row_owner_kind: None,
                allowed_operations: &[CommsTrustAuthorityOperation::PublicAdd],
                obligation_fields: &["edge", "local_peer_id", "peer_id", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_external_peer_trust_wiring.rs",
                required_imports: &external_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_external_peer_trust_unwiring",
                producer_instance: "mob",
                effect_variant: "ExternalPeerTrustUnwiringRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustUnwiring,
                row_owner_kind: Some(
                    CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                ),
                allowed_operations: &[CommsTrustAuthorityOperation::PublicRemove],
                obligation_fields: &["edge", "local_peer_id", "peer_id", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_external_peer_trust_unwiring.rs",
                required_imports: &external_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_external_peer_trust_repair",
                producer_instance: "mob",
                effect_variant: "ExternalPeerTrustRepairRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustRepair,
                row_owner_kind: Some(
                    CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                ),
                allowed_operations: &[CommsTrustAuthorityOperation::PublicAdd],
                obligation_fields: &["edge", "local_peer_id", "peer_id", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_external_peer_trust_repair.rs",
                required_imports: &external_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_external_peer_reciprocal_trust",
                producer_instance: "mob",
                effect_variant: "ExternalPeerReciprocalTrustRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind: CommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust,
                row_owner_kind: Some(
                    CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                ),
                allowed_operations: &[CommsTrustAuthorityOperation::PublicAdd],
                obligation_fields: &["key", "edge", "peer_id", "peer_endpoint", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_external_peer_reciprocal_trust.rs",
                required_imports: &reciprocal_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
            trust_handoff_protocol(TrustHandoffProtocolSpec {
                name: "mob_external_peer_reciprocal_trust_removal",
                producer_instance: "mob",
                effect_variant: "ExternalPeerReciprocalTrustRemovalRequested",
                realizing_actor: "mob_comms_trust_owner",
                source_kind:
                    CommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrustRemoval,
                row_owner_kind: Some(
                    CommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                ),
                allowed_operations: &[CommsTrustAuthorityOperation::PublicRemove],
                obligation_fields: &["key", "edge", "peer_id", "epoch"],
                module_path: "crates/meerkat-mob/src/generated/protocol_mob_external_peer_reciprocal_trust_removal.rs",
                required_imports: &reciprocal_removal_imports,
                effect_enum_path: "crate::machines::mob_machine::MobMachineEffect",
                transition_type_path: "crate::machines::mob_machine::MobMachineTransition",
            }),
        ],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![CompositionInvariant {
            name: "mob_member_peer_overlay_protocol_covered".into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("mob"),
                effect_variant: ev_id("MemberPeerOverlayAuthorized"),
                protocol_name: protocol_id("mob_member_peer_overlay"),
            },
            statement: "peer-only bridge trust overlay facts cross from MobMachine into bridge reconciliation only through the explicit `mob_member_peer_overlay` generated handoff protocol".into(),
            references_machines: vec![mi_id("mob"), mi_id("meerkat")],
            references_actors: vec![act_id("mob_kernel"), act_id("mob_comms_trust_owner")],
        }],
        witnesses: vec![witness("comms_trust_projection_round_trip", &[])],
        deep_domain_cardinality: 2,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// Host composition for the durable supervisor-binding trust protocols and
/// the structurally separate one-shot response-route protocol — C-F2 step-lock
/// formalisation for the trust-edge mutation that runs alongside
/// `BindSupervisor` / `AuthorizeSupervisor` / `RevokeSupervisor`
/// transitions on `MeerkatMachine`.
///
/// The canonical `MeerkatMachine` already owns the authoritative
/// supervisor-binding fact (`supervisor_binding_kind` +
/// `supervisor_bound_*`), but the companion trust edge in
/// `meerkat-comms::Router` was mutated by the shell as a separate step
/// today (see `crates/meerkat-runtime/src/meerkat_machine/dsl.rs` DSL comment
/// `:114-134` and `state-scope-audit.md` §3 row F2).
///
/// C-F2 formalises the step-lock as a generated obligation publication
/// so the companion trust-edge mutation crosses from the
/// supervisor-binding authority through minted generated trust-mutation
/// authority, not via a raw shell call that the machine forgets about. The canonical
/// `MeerkatMachine` effects host the `handoff_protocol` annotations;
/// the realising actor `supervisor_bridge_owner` corresponds to
/// `meerkat-runtime::comms_drain`, which calls
/// `meerkat-comms::Router::{add,remove}_trusted_peer(...)` only with a
/// generated `CommsTrustMutationAuthority`.
///
/// Two protocols:
///
/// * `supervisor_trust_publish` — publish trust edge (add trusted
///   peer). Emitted alongside `BindSupervisor` and
///   `AuthorizeSupervisor`. The generated obligation authorizes the
///   private trust add/removal cleanup authority for the declared peer
///   and epoch.
/// * `supervisor_trust_revoke` — revoke trust edge (remove trusted
///   peer). Emitted alongside `RevokeSupervisor` and during the
///   previous-supervisor cleanup half of `AuthorizeSupervisor`. The
///   generated obligation authorizes only the matching private trust
///   removal.
///
/// `closure_policy` is `PublicationOnly` for both: the generated
/// obligation mints the only trust-mutation authority the owning shell
/// can spend, and there is no feedback input back into `MeerkatMachine`.
/// `liveness_annotation` documents that publication is consumed under
/// the comms transport's liveness guarantee.
///
/// Mode: EffectExtractor. The owner (`comms_drain`) consumes the
/// obligation via the generated extractor, calls `router.add_trusted_peer`
/// / `remove_trusted_peer` with the generated trust-mutation authority.
/// The generated surface owns obligation extraction and authority minting;
/// the hand-written owner can only spend that authority.
fn supervisor_trust_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("supervisor_trust_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("meerkat"),
            machine_name: mach_id("MeerkatMachine"),
            actor: act_id("meerkat_kernel"),
        }],
        actors: vec![machine_actor("meerkat_kernel"), owner_actor("supervisor_bridge_owner")],
        handoff_protocols: vec![
            EffectHandoffProtocol {
                name: protocol_id("supervisor_trust_publish"),
                producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("PublishSupervisorTrustEdge"),
                realizing_actor: act_id("supervisor_bridge_owner"),
                // Correlation on `peer_id + epoch` — the same tuple
                // `RevokeSupervisor` guards on (`peer_id_matches_current`
                // + `epoch_matches_current`) so the obligation ack
                // cannot be confused across a rotation.
                correlation_fields: vec![fld_id("peer_id"), fld_id("epoch")],
                obligation_fields: vec![
                    fld_id("local_endpoint"),
                    fld_id("peer_id"),
                    fld_id("name"),
                    fld_id("address"),
                    fld_id("signing_public_key"),
                    fld_id("epoch"),
                ],
                allowed_feedback_inputs: vec![],
                closure_policy: ClosurePolicy::PublicationOnly,
                liveness_annotation: Some(
                    "generated supervisor trust authority publication is consumed under comms transport liveness"
                        .into(),
                ),
                comms_trust_authority: Some(CommsTrustAuthorityProtocol {
                    source_kind: CommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish,
                    row_owner_kind: None,
                    allowed_operations: vec![
                        CommsTrustAuthorityOperation::PrivateAdd,
                        CommsTrustAuthorityOperation::PrivateRemove,
                    ],
                }),
                durable_marker: None,
                teardown: None,
                rust: ProtocolRustBinding {
                    module_path:
                        "crates/meerkat-runtime/src/generated/protocol_supervisor_trust_publish.rs".into(),
                    generation_mode: ProtocolGenerationMode::EffectExtractor,
                    required_imports: vec![
                        "use crate::meerkat_machine::dsl::{MeerkatMachineEffect, MeerkatMachineTransition, PeerEndpoint};".into(),
                    ],
                    authority_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineAuthority".into(),
                    ),
                    mutator_trait_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineMutator".into(),
                    ),
                    input_enum_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineInput".into(),
                    ),
                    effect_enum_path: Some("crate::meerkat_machine::dsl::MeerkatMachineEffect".into()),
                    transition_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineTransition".into(),
                    ),
                    error_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineTransitionError".into(),
                    ),
                    executor_trigger_input_variant: None,
                    bridge_source_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineEffect".into(),
                    ),
                    helper_return_shape: ProtocolHelperReturnShape::Obligations,
                    handle_trait_path: None,
                    handle_feedback_bindings: vec![],
                    input_payload_module_path: None,
                    additional_modes: vec![],
                },
            },
            EffectHandoffProtocol {
                name: protocol_id("supervisor_trust_revoke"),
                producer_instance: mi_id("meerkat"),
                effect_variant: ev_id("RevokeSupervisorTrustEdge"),
                realizing_actor: act_id("supervisor_bridge_owner"),
                correlation_fields: vec![fld_id("peer_id"), fld_id("epoch")],
                obligation_fields: vec![
                    fld_id("local_endpoint"),
                    fld_id("peer_id"),
                    fld_id("epoch"),
                ],
                allowed_feedback_inputs: vec![],
                closure_policy: ClosurePolicy::PublicationOnly,
                liveness_annotation: Some(
                    "generated supervisor trust authority publication is consumed under comms transport liveness"
                        .into(),
                ),
                comms_trust_authority: Some(CommsTrustAuthorityProtocol {
                    source_kind: CommsTrustAuthoritySourceKind::MeerkatMachineSupervisorRevoke,
                    row_owner_kind: Some(
                        CommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish,
                    ),
                    allowed_operations: vec![CommsTrustAuthorityOperation::PrivateRemove],
                }),
                durable_marker: None,
                teardown: None,
                rust: ProtocolRustBinding {
                    module_path:
                        "crates/meerkat-runtime/src/generated/protocol_supervisor_trust_revoke.rs".into(),
                    generation_mode: ProtocolGenerationMode::EffectExtractor,
                    required_imports: vec![
                        "use crate::meerkat_machine::dsl::{MeerkatMachineEffect, MeerkatMachineTransition, PeerEndpoint};".into(),
                    ],
                    authority_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineAuthority".into(),
                    ),
                    mutator_trait_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineMutator".into(),
                    ),
                    input_enum_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineInput".into(),
                    ),
                    effect_enum_path: Some("crate::meerkat_machine::dsl::MeerkatMachineEffect".into()),
                    transition_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineTransition".into(),
                    ),
                    error_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineTransitionError".into(),
                    ),
                    executor_trigger_input_variant: None,
                    bridge_source_type_path: Some(
                        "crate::meerkat_machine::dsl::MeerkatMachineEffect".into(),
                    ),
                    helper_return_shape: ProtocolHelperReturnShape::Obligations,
                    handle_trait_path: None,
                    handle_feedback_bindings: vec![],
                    input_payload_module_path: None,
                    additional_modes: vec![],
                },
            },
        ],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![
            CompositionInvariant {
                name: "supervisor_trust_publish_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("meerkat"),
                    effect_variant: ev_id("PublishSupervisorTrustEdge"),
                    protocol_name: protocol_id("supervisor_trust_publish"),
                },
                statement: "supervisor trust-edge publication crosses from the supervisor-binding authority into runtime trust mutation only through the explicit `supervisor_trust_publish` protocol and its generated trust authority".into(),
                references_machines: vec![mi_id("meerkat")],
                references_actors: vec![act_id("meerkat_kernel"), act_id("supervisor_bridge_owner")],
            },
            CompositionInvariant {
                name: "supervisor_trust_revoke_protocol_covered".into(),
                kind: CompositionInvariantKind::HandoffProtocolCovered {
                    producer_instance: mi_id("meerkat"),
                    effect_variant: ev_id("RevokeSupervisorTrustEdge"),
                    protocol_name: protocol_id("supervisor_trust_revoke"),
                },
                statement: "supervisor trust-edge revocation crosses from the supervisor-binding authority into runtime trust mutation only through the explicit `supervisor_trust_revoke` protocol and its generated trust authority".into(),
                references_machines: vec![mi_id("meerkat")],
                references_actors: vec![act_id("meerkat_kernel"), act_id("supervisor_bridge_owner")],
            },
        ],
        witnesses: vec![
            witness("supervisor_trust_publish_round_trip", &[]),
            witness("supervisor_trust_revoke_round_trip", &[]),
        ],
        deep_domain_cardinality: 2,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// Host composition for the `mob_destroying_session_ingress` handoff
/// obligation — C-F3 step-lock formalisation for the mob-destroy →
/// session-ingress-detach seam.
///
/// State-scope-audit row F3 flagged that `MeerkatMachine` carries a
/// `peer_ingress_mob_id: Option<MobId>` with no structural
/// "mob-exists" invariant (`crates/meerkat-machine-schema/src/catalog/dsl/
/// meerkat_machine.rs:112`). When a mob is destroyed, every session
/// whose peer-ingress ownership was `MobOwned` by that mob must
/// receive `DetachIngress` first — otherwise the session is left
/// holding a dangling `peer_ingress_mob_id` on a now-retired mob. The
/// canonical `meerkat_mob_seam` route `destroy_request_reaches_meerkat`
/// (`RequestRuntimeDestroy` → `Destroy` input) carries no such
/// ordering guarantee; the shell (`meerkat-mob::runtime::actor::
/// handle_destroy`) retires each member before the `Destroy` input
/// lands, but that ordering is convention, not contract.
///
/// C-F3 closes that seam with a generated obligation pair. The
/// `mob_destroying_session_ingress` protocol declares:
///
/// * producer: canonical `MobMachine` effect
///   `RequestSessionIngressDetachForMobDestroy { mob_id,
///   agent_runtime_id }`, emitted from the mob's destroy path before
///   any `RequestRuntimeDestroy` is routed;
/// * realising actor: `mob_destroy_session_ingress_owner`, which calls
///   `DetachIngress` on the target session's `MeerkatMachine`;
/// * feedback: `SessionIngressDetachedForMobDestroy { mob_id,
///   agent_runtime_id }` on success, or
///   `SessionIngressDetachFailedForMobDestroy { mob_id,
///   agent_runtime_id, reason }` on failure (the mob's destroy report
///   surfaces the typed reason and holds off the `RequestRuntimeDestroy`).
///
/// `closure_policy` is `AckRequired`. Correlation on `mob_id +
/// agent_runtime_id` — the same tuple the runtime shell needs to
/// route the detach to the correct session's DSL authority.
///
/// The `xtask seam-inventory` destroy-obligation-pairing check
/// (`## Destroy-obligation Pairing`) asserts that every canonical
/// routed effect whose name contains "Destroy" has a paired handoff
/// protocol that threads the ingress-detach ack before destroy, and
/// this composition is the declarative witness that pair exists for
/// the `meerkat_mob_seam` route.
///
/// Mode: EffectExtractor. The mob runtime's `handle_destroy` path is the
/// effect producer today; when the canonical DSL macro grows
/// `handoff_protocol` syntax the bridge can retire and the effect
/// emission can move to `MobMachine::DestroyMob`.
fn mob_destroy_session_ingress_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("mob_destroy_session_ingress_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("mob"),
            machine_name: mach_id("MobMachine"),
            actor: act_id("mob_kernel"),
        }],
        actors: vec![machine_actor("mob_kernel"), owner_actor("mob_destroy_session_ingress_owner")],
        handoff_protocols: vec![EffectHandoffProtocol {
            name: protocol_id("mob_destroying_session_ingress"),
            producer_instance: mi_id("mob"),
            effect_variant: ev_id("RequestSessionIngressDetachForMobDestroy"),
            realizing_actor: act_id("mob_destroy_session_ingress_owner"),
            correlation_fields: vec![fld_id("mob_id"), fld_id("agent_runtime_id")],
            obligation_fields: vec![fld_id("mob_id"), fld_id("agent_runtime_id")],
            // C-F3 destroy-obligation pairing: the bridge machine's
            // surface-only inputs already declare the two typed acks
            // (`SessionIngressDetachedForMobDestroy` on success,
            // `SessionIngressDetachFailedForMobDestroy` on failure).
            // Declaring them here wires the schema so the seam-inventory
            // destroy-obligation audit sees the paired detach ack for
            // `MobMachine::RequestRuntimeDestroy` and the `mob-destroy →
            // session-detach` ordering cannot regress silently.
            allowed_feedback_inputs: vec![
                FeedbackInputRef {
                    machine_instance: mi_id("mob"),
                    input_variant: iv_id("SessionIngressDetachedForMobDestroy"),
                    field_bindings: vec![
                        FeedbackFieldBinding {
                            input_field: fld_id("mob_id"),
                            source: FeedbackFieldSource::ObligationField(fld_id("mob_id")),
                        },
                        FeedbackFieldBinding {
                            input_field: fld_id("agent_runtime_id"),
                            source: FeedbackFieldSource::ObligationField(fld_id(
                                "agent_runtime_id",
                            )),
                        },
                    ],
                },
                FeedbackInputRef {
                    machine_instance: mi_id("mob"),
                    input_variant: iv_id("SessionIngressDetachFailedForMobDestroy"),
                    field_bindings: vec![
                        FeedbackFieldBinding {
                            input_field: fld_id("mob_id"),
                            source: FeedbackFieldSource::ObligationField(fld_id("mob_id")),
                        },
                        FeedbackFieldBinding {
                            input_field: fld_id("agent_runtime_id"),
                            source: FeedbackFieldSource::ObligationField(fld_id(
                                "agent_runtime_id",
                            )),
                        },
                        FeedbackFieldBinding {
                            input_field: fld_id("reason"),
                            source: FeedbackFieldSource::OwnerContext("reason".into()),
                        },
                    ],
                },
            ],
            closure_policy: ClosurePolicy::AckRequired,
            liveness_annotation: Some(
                "eventual feedback: the mob destroy path awaits each session's DetachIngress ack before requesting runtime destroy"
                    .into(),
            ),
            comms_trust_authority: None,
            durable_marker: None,
            // C-F3: this protocol IS the detach-before-destroy obligation the
            // `destroy_request_reaches_meerkat` route names as its paired
            // `detach_obligation` — declared typed, not inferred from names.
            teardown: Some(TeardownObligationClass::DetachBeforeDestroy),
            rust: ProtocolRustBinding {
                module_path:
                    "crates/meerkat-mob/src/generated/protocol_mob_destroying_session_ingress.rs"
                        .into(),
                generation_mode: ProtocolGenerationMode::EffectExtractor,
                required_imports: vec![
                    "use crate::machines::mob_machine::{AgentRuntimeId, MobId, MobMachineAuthority, MobMachineEffect, MobMachineInput, MobMachineMutator, MobMachineTransition, MobMachineTransitionError};".into(),
                ],
                authority_type_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineAuthority".into(),
                ),
                mutator_trait_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineMutator".into(),
                ),
                input_enum_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineInput".into(),
                ),
                effect_enum_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineEffect".into(),
                ),
                transition_type_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineTransition".into(),
                ),
                error_type_path: Some(
                    "crate::machines::mob_machine::dsl::MobMachineTransitionError".into(),
                ),
                executor_trigger_input_variant: None,
                bridge_source_type_path: None,
                helper_return_shape: ProtocolHelperReturnShape::Obligations,
                handle_trait_path: None,
                handle_feedback_bindings: vec![],
                input_payload_module_path: None,
                additional_modes: vec![],
            },
        }],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![CompositionInvariant {
            name: "mob_destroying_session_ingress_protocol_covered".into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("mob"),
                effect_variant: ev_id("RequestSessionIngressDetachForMobDestroy"),
                protocol_name: protocol_id("mob_destroying_session_ingress"),
            },
            statement: "mob destroying its runtime crosses from the mob authority back into meerkat acknowledgement only through the explicit `mob_destroying_session_ingress` protocol: DetachIngress is fired against the target session and acknowledged before RequestRuntimeDestroy is routed".into(),
            references_machines: vec![mi_id("mob")],
            references_actors: vec![act_id("mob_kernel"), act_id("mob_destroy_session_ingress_owner")],
        }],
        witnesses: vec![witness("mob_destroying_session_ingress_round_trip", &[])],
        deep_domain_cardinality: 2,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// Host composition for the `auth_lease_lifecycle_publication` handoff
/// protocol — wave-d D-c closes the AuthMachine composition-registry
/// orphan. Until this composition landed, the canonical per-binding
/// `AuthMachine` (`catalog::dsl::auth_machine`) was declared in
/// `canonical_machine_schemas()` but had zero references in the
/// composition registry: its `EmitLifecycleEvent { new_state }`
/// External-disposition effect crossed to the runtime's
/// `RuntimeAuthLeaseHandle` owner as an undeclared seam.
///
/// The canonical `AuthMachine` now hosts the
/// `auth_lease_lifecycle_publication` handoff annotation directly on
/// `EmitLifecycleEvent`; no bridge machine or mirrored route is
/// allowed to stand between the lifecycle owner and the runtime
/// auth-lease owner.
///
/// Mode: `EffectExtractor` with zero declared feedback inputs.
/// `AuthMachine`'s own transitions already carry the authoritative
/// phase progression (`Valid` -> `Expiring` -> `Refreshing` ->
/// {`Valid`, `ReauthRequired`} -> `Released`); the runtime owner
/// consumes the publication purely to refresh the projection consumed
/// by provider callbacks and the refresh/reauth policy surface. There
/// is no feedback input on `AuthMachine` for this obligation — the
/// DSL's state is the source of truth, and no ack is required. Per
/// validator contract
/// (`composition::validate_generation_mode_binding`), an
/// `EffectExtractor` protocol with neither authority plumbing nor any
/// feedback inputs is accepted without requiring a stacked
/// `HandleBridge` mode.
///
/// Actors:
/// - `auth_machine_authority` (Machine) — canonical `AuthMachine`.
/// - `auth_lease_owner` (Owner) — realising actor; corresponds to
///   `meerkat-runtime::handles::auth_lease::RuntimeAuthLeaseHandle`.
pub fn auth_lease_bundle_composition() -> CompositionSchema {
    CompositionSchema {
        name: comp_id("auth_lease_bundle"),
        machines: vec![MachineInstance {
            instance_id: mi_id("auth_machine"),
            machine_name: mach_id("AuthMachine"),
            actor: act_id("auth_machine_authority"),
        }],
        actors: vec![
            machine_actor("auth_machine_authority"),
            owner_actor("auth_lease_owner"),
        ],
        handoff_protocols: vec![EffectHandoffProtocol {
            // 0.7.2 D1 drain obligation: release teardown must terminally
            // cancel in-flight OAuth flows before `Release` commits (the
            // machine-side completion witness is Release's
            // `oauth_release_drained` guard). Same-composition owner drain —
            // not a cross-machine DestroyRequest route — so no C-F3
            // `teardown` class (a DetachBeforeDestroy declaration with no
            // pairing route is a dangling-teardown audit error).
            name: protocol_id("auth_release_oauth_flow_drain"),
            producer_instance: mi_id("auth_machine"),
            effect_variant: ev_id("CancelOAuthFlowsForRelease"),
            realizing_actor: act_id("auth_lease_owner"),
            correlation_fields: vec![],
            obligation_fields: vec![
                fld_id("browser_flow_ids"),
                fld_id("device_flow_ids"),
            ],
            allowed_feedback_inputs: vec![
                FeedbackInputRef {
                    machine_instance: mi_id("auth_machine"),
                    input_variant: iv_id("ExpireOAuthBrowserFlow"),
                    field_bindings: vec![FeedbackFieldBinding {
                        input_field: fld_id("flow_id"),
                        // The expired flow must be one the drain obligation
                        // carries; the feedback discharges only that member.
                        source: FeedbackFieldSource::ObligationMember(fld_id("browser_flow_ids")),
                    }],
                },
                FeedbackInputRef {
                    machine_instance: mi_id("auth_machine"),
                    input_variant: iv_id("ExpireOAuthDeviceFlow"),
                    field_bindings: vec![FeedbackFieldBinding {
                        input_field: fld_id("flow_id"),
                        source: FeedbackFieldSource::ObligationMember(fld_id("device_flow_ids")),
                    }],
                },
            ],
            closure_policy: ClosurePolicy::AckRequired,
            liveness_annotation: Some(
                "eventual feedback: release_lease discharges the drain by firing \
                 a terminal Expire* feedback per drained flow id before committing \
                 `Release`; the Release guard `oauth_release_drained` is the \
                 machine-side completion witness"
                    .into(),
            ),
            comms_trust_authority: None,
            durable_marker: None,
            teardown: None,
            rust: ProtocolRustBinding {
                module_path:
                    "crates/meerkat-runtime/src/generated/protocol_auth_release_oauth_flow_drain.rs"
                        .into(),
                generation_mode: ProtocolGenerationMode::EffectExtractor,
                required_imports: vec![
                    "use crate::auth_machine::dsl::{AuthMachineAuthority, AuthMachineEffect, AuthMachineInput, AuthMachineMutator, AuthMachineTransition, AuthMachineTransitionError};".into(),
                ],
                authority_type_path: Some("crate::auth_machine::dsl::AuthMachineAuthority".into()),
                mutator_trait_path: Some("crate::auth_machine::dsl::AuthMachineMutator".into()),
                input_enum_path: Some("crate::auth_machine::dsl::AuthMachineInput".into()),
                effect_enum_path: Some("crate::auth_machine::dsl::AuthMachineEffect".into()),
                transition_type_path: Some("crate::auth_machine::dsl::AuthMachineTransition".into()),
                error_type_path: Some(
                    "crate::auth_machine::dsl::AuthMachineTransitionError".into(),
                ),
                executor_trigger_input_variant: None,
                bridge_source_type_path: None,
                helper_return_shape: ProtocolHelperReturnShape::Obligations,
                handle_trait_path: None,
                handle_feedback_bindings: vec![],
                input_payload_module_path: None,
                additional_modes: vec![],
            },
        },
        EffectHandoffProtocol {
            name: protocol_id("auth_lease_lifecycle_publication"),
            producer_instance: mi_id("auth_machine"),
            effect_variant: ev_id("EmitLifecycleEvent"),
            realizing_actor: act_id("auth_lease_owner"),
            correlation_fields: vec![fld_id("new_state")],
            obligation_fields: vec![
                fld_id("new_state"),
                fld_id("expires_at"),
                fld_id("credential_generation"),
                fld_id("credential_published_at_millis"),
            ],
            allowed_feedback_inputs: vec![],
            closure_policy: ClosurePolicy::PublicationOnly,
            liveness_annotation: Some(
                "informative publication: AuthMachine's own transitions carry the \
                 authoritative phase fact; runtime owner refreshes the lease-state \
                 projection under task-scheduling fairness"
                    .into(),
            ),
            comms_trust_authority: None,
            durable_marker: Some(DurableMarkerProtocol {
                metadata_key: "meerkat_auth_lifecycle".into(),
                previous_metadata_key: "meerkat_previous_metadata".into(),
                published_field: "published".into(),
                version_field: "version".into(),
                authority_field: "authority".into(),
                protocol_field: "protocol".into(),
                credential_kind_field: "credential_kind".into(),
                realm_field: "realm".into(),
                binding_field: "binding".into(),
                profile_field: "profile".into(),
                account_field: "account".into(),
                schema_version: 5,
                phase: DurableMarkerFieldBinding {
                    marker_field: "phase".into(),
                    obligation_field: fld_id("new_state"),
                },
                expires_at: DurableMarkerFieldBinding {
                    marker_field: "expires_at".into(),
                    obligation_field: fld_id("expires_at"),
                },
                // The marker's generation is the lease's marker generation:
                // the adopted marker generation when the lease records one
                // (a publication it took from another process's record below
                // its own generation), else the lifecycle event's
                // `credential_generation`, which this binding names.
                generation: DurableMarkerFieldBinding {
                    marker_field: "generation".into(),
                    obligation_field: fld_id("credential_generation"),
                },
                credential_published_at_millis: DurableMarkerFieldBinding {
                    marker_field: "credential_published_at_millis".into(),
                    obligation_field: fld_id("credential_published_at_millis"),
                },
                relation: DurableMarkerRelationProtocol::AuthLeaseCredentialPublication,
            }),
            teardown: None,
            rust: ProtocolRustBinding {
                module_path:
                    "crates/meerkat-runtime/src/generated/protocol_auth_lease_lifecycle_publication.rs"
                        .into(),
                generation_mode: ProtocolGenerationMode::EffectExtractor,
                required_imports: vec![
                    "use crate::auth_machine::dsl::{AuthLifecyclePhase, AuthMachineEffect, AuthMachineTransition};".into(),
                ],
                authority_type_path: None,
                mutator_trait_path: None,
                input_enum_path: None,
                effect_enum_path: Some("crate::auth_machine::dsl::AuthMachineEffect".into()),
                transition_type_path: Some("crate::auth_machine::dsl::AuthMachineTransition".into()),
                error_type_path: None,
                executor_trigger_input_variant: None,
                bridge_source_type_path: None,
                helper_return_shape: ProtocolHelperReturnShape::Obligations,
                handle_trait_path: None,
                handle_feedback_bindings: vec![],
                input_payload_module_path: None,
                additional_modes: vec![],
            },
        }],
        entry_inputs: vec![],
        routes: vec![],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants: vec![CompositionInvariant {
            name: "auth_release_oauth_flow_drain_protocol_covered".into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("auth_machine"),
                effect_variant: ev_id("CancelOAuthFlowsForRelease"),
                protocol_name: protocol_id("auth_release_oauth_flow_drain"),
            },
            statement: "every release-drain obligation AuthMachine mints for \
                    in-flight OAuth flows crosses to the runtime auth-lease owner \
                    through the explicit `auth_release_oauth_flow_drain` protocol \
                    and is closed by terminal Expire* feedback before `Release` \
                    commits, rather than by ad-hoc shell reads of flow membership"
                .into(),
            references_machines: vec![mi_id("auth_machine")],
            references_actors: vec![act_id("auth_machine_authority"), act_id("auth_lease_owner")],
        },
        CompositionInvariant {
            name: "auth_lease_lifecycle_publication_protocol_covered".into(),
            kind: CompositionInvariantKind::HandoffProtocolCovered {
                producer_instance: mi_id("auth_machine"),
                effect_variant: ev_id("EmitLifecycleEvent"),
                protocol_name: protocol_id("auth_lease_lifecycle_publication"),
            },
            statement: "every AuthMachine lifecycle-phase transition's external \
                    publication crosses into the runtime auth-lease owner through the \
                    explicit `auth_lease_lifecycle_publication` protocol rather than \
                    ad-hoc shell observation"
                .into(),
            references_machines: vec![mi_id("auth_machine")],
            references_actors: vec![act_id("auth_machine_authority"), act_id("auth_lease_owner")],
        }],
        witnesses: vec![
            auth_freshness_expiry_witness(),
            auth_expiring_refresh_witness(),
            auth_release_drains_oauth_flow_witness(OAuthFlowKind::Browser),
            auth_release_drains_oauth_flow_witness(OAuthFlowKind::Device),
        ],
        deep_domain_cardinality: 2,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

/// One work order, the subject item of this graph it moves (with the
/// admission identity an item it creates binds), and the attention bound to
/// that item.
///
/// The order machine owns which acts a move of the order carries for the
/// item and its attention, and names each as an effect; this composition
/// routes every one of them to the item's or the attention's own machine.
/// The order's one commit (`WorkGraphStore::commit_order_step`) realizes the
/// routes of a move atomically, beside the order itself.
///
/// It is where an attention Stop that an order causes is declared. An
/// attention Stop has three declared origins across two compositions: a
/// terminal close of the work item (`workgraph_attention_bundle` declares it
/// for the item service's own close; this composition declares the same
/// route as an order's close realizes it), an order severed at its holder's
/// seat end, and an accepted transfer (both declared here, as the order's
/// `StopSubjectAttention`).
pub fn work_order_item_bundle_composition() -> CompositionSchema {
    const STOP_ORIGINS: &str = "An attention Stop has three declared origins across two compositions: (1) a terminal close of the work item (the WorkGraph Closed effect), declared in `workgraph_attention_bundle` as `work_item_close_stops_attention` for the item service's own close and here as `work_order_item_close_stops_attention` for the close an order's commit makes; (2) an order severed at its holder's seat end and (3) an accepted transfer, both declared here as `work_order_stops_attention` (the order's StopSubjectAttention effect). A lapse, an expiry, a decline, a withdrawal, a replacement and a hand-over stop nothing";
    let literal = |to_field: &str, expr: Expr| RouteFieldBinding {
        to_field: fld_id(to_field),
        source: RouteBindingSource::Literal(expr),
    };
    let to_item = |name: &str, effect: &str, input: &str, bindings: &[RouteFieldBinding]| {
        route(
            name,
            "order",
            effect,
            "workgraph",
            RouteTargetKind::Input,
            input,
            bindings,
        )
    };
    let close_bindings = [
        bind("expected_revision", "expected_revision"),
        bind("at_utc_ms", "at_utc_ms"),
    ];
    let stop_bindings = [
        bind("at_utc_ms", "at_utc_ms"),
        owner_bind("expected_revision"),
    ];
    // (route, source instance, effect, target instance, input, what the pair says)
    let routes: [(&str, &str, &str, &str, &str, &str); 9] = [
        (
            "work_order_assign_creates_item",
            "order",
            "CreateSubjectItem",
            "workgraph",
            "CreateOpen",
            "an accepted assignment creates the item its offer proposed, in the order's own commit and under no admission key of its own (the admission identity is the accept's key)",
        ),
        (
            "work_order_item_create_binds_admission",
            "workgraph",
            "Created",
            "admission",
            "Bind",
            "the item an accepted assignment creates binds its admission identity as every created item does: unkeyed, since the accept's own key is the identity of that commit",
        ),
        (
            "work_order_accept_claims_item",
            "order",
            "ClaimSubjectItem",
            "workgraph",
            "Claim",
            "an accepted assignment and an accepted transfer claim the subject item for the acceptor, at the item revision the order names: the created item's first revision, or the revision after the offerer's release",
        ),
        (
            "work_order_releases_item",
            "order",
            "ReleaseSubjectItem",
            "workgraph",
            "Release",
            "an accepted transfer releases the offerer's claim and a sever at a seat end releases the gone holder's, at the item revision the order names",
        ),
        (
            "work_order_close_completes_item",
            "order",
            "CloseSubjectItemCompleted",
            "workgraph",
            "CloseCompleted",
            "a holder's closure that states the work done closes the subject item as completed, at the item revision read with the subject",
        ),
        (
            "work_order_close_fails_item",
            "order",
            "CloseSubjectItemFailed",
            "workgraph",
            "CloseFailed",
            "a holder's closure that states the work failed closes the subject item as failed, at the item revision read with the subject",
        ),
        (
            "work_order_close_cancels_item",
            "order",
            "CloseSubjectItemCancelled",
            "workgraph",
            "CloseCancelled",
            "a holder's closure that states the work cancelled closes the subject item as cancelled, at the item revision read with the subject",
        ),
        (
            "work_order_item_close_stops_attention",
            "workgraph",
            "Closed",
            "attention",
            "Stop",
            "the item's terminal close that an order's closure makes stops the attention bound to the item, as the item service's own close does",
        ),
        (
            "work_order_stops_attention",
            "order",
            "StopSubjectAttention",
            "attention",
            "Stop",
            "a sever at a seat end and an accepted transfer stop the attention bound to the subject item: it goes with the holder that gave the item up",
        ),
    ];
    let actor_of = |instance: &str| match instance {
        "order" => "order_authority",
        "workgraph" => "workgraph_authority",
        "admission" => "admission_authority",
        _ => "attention_authority",
    };
    let mut invariants = Vec::new();
    for (name, from, effect, to, input, says) in routes {
        let stops = input == "Stop";
        let references_machines = vec![mi_id(from), mi_id(to)];
        let references_actors = vec![act_id(actor_of(from)), act_id(actor_of(to))];
        invariants.push(CompositionInvariant {
            name: format!("{name}_route_present"),
            kind: CompositionInvariantKind::RoutePresent {
                from_machine: mi_id(from),
                effect_variant: ev_id(effect),
                to_machine: mi_id(to),
                input_variant: rv(RouteTargetKind::Input, input),
            },
            statement: if stops {
                format!("structural: {says}. {STOP_ORIGINS}")
            } else {
                format!("structural: {says}")
            },
            references_machines: references_machines.clone(),
            references_actors: references_actors.clone(),
        });
        invariants.push(CompositionInvariant {
            name: format!("{name}_originates_from_its_effect"),
            kind: CompositionInvariantKind::ObservedRouteInputOriginatesFromEffect {
                route_name: route_id(name),
                to_machine: mi_id(to),
                input_variant: rv(RouteTargetKind::Input, input),
                from_machine: mi_id(from),
                effect_variant: ev_id(effect),
            },
            statement: format!(
                "observed provenance: every {to} {input} that arrives over {name} originates from the {from} {effect} effect with the same payload; the check is scoped to this route, so an input of the same kind that arrives over another declared route is judged by that route's own invariant"
            ),
            references_machines,
            references_actors,
        });
    }
    CompositionSchema {
        name: comp_id("work_order_item_bundle"),
        machines: vec![
            MachineInstance {
                instance_id: mi_id("order"),
                machine_name: mach_id("WorkOrderLifecycleMachine"),
                actor: act_id("order_authority"),
            },
            MachineInstance {
                instance_id: mi_id("workgraph"),
                machine_name: mach_id("WorkGraphLifecycleMachine"),
                actor: act_id("workgraph_authority"),
            },
            MachineInstance {
                instance_id: mi_id("attention"),
                machine_name: mach_id("WorkAttentionLifecycleMachine"),
                actor: act_id("attention_authority"),
            },
            MachineInstance {
                instance_id: mi_id("admission"),
                machine_name: mach_id("WorkItemAdmissionMachine"),
                actor: act_id("admission_authority"),
            },
        ],
        actors: vec![
            machine_actor("order_authority"),
            machine_actor("workgraph_authority"),
            machine_actor("attention_authority"),
            machine_actor("admission_authority"),
        ],
        handoff_protocols: vec![],
        entry_inputs: vec![],
        routes: vec![
            // The created item is the plain item its offer proposed, as the
            // default create request makes it: no dates, no blockers yet,
            // the default completion and join policies, and no admission
            // identity of its own.
            to_item(
                "work_order_assign_creates_item",
                "CreateSubjectItem",
                "CreateOpen",
                &[
                    literal("due_at_utc_ms", Expr::None),
                    literal("not_before_utc_ms", Expr::None),
                    literal("snoozed_until_utc_ms", Expr::None),
                    literal(
                        "completion_policy",
                        named_variant("WorkCompletionPolicy", "SelfAttest"),
                    ),
                    literal("completion_supervisor_owner_key", Expr::None),
                    literal("completion_reviewer_quorum_threshold", Expr::None),
                    literal("unresolved_blocker_count", Expr::U64(0)),
                    literal(
                        "failed_child_join_policy",
                        named_variant("FailedChildJoinPolicy", "RequireSuccess"),
                    ),
                    literal(
                        "cancelled_child_join_policy",
                        named_variant("CancelledChildJoinPolicy", "RequireSuccess"),
                    ),
                    literal("admission_key", Expr::None),
                    literal("admission_request_digest", Expr::None),
                ],
            ),
            route(
                "work_order_item_create_binds_admission",
                "workgraph",
                "Created",
                "admission",
                RouteTargetKind::Input,
                "Bind",
                &[
                    bind("admission_key", "admission_key"),
                    bind("request_digest", "admission_request_digest"),
                ],
            ),
            // The order holds no identity: the acceptor's key is the
            // owner's. The commit applies the claim only where the item's
            // child join is satisfied (a claim the item refuses fails the
            // whole commit). The claim's lease is the holder lease the
            // order's terms state; the route names no value for it.
            to_item(
                "work_order_accept_claims_item",
                "ClaimSubjectItem",
                "Claim",
                &[
                    bind("expected_revision", "expected_revision"),
                    bind("now_utc_ms", "at_utc_ms"),
                    owner_bind("owner_key"),
                    literal("child_join_satisfied", Expr::Bool(true)),
                ],
            ),
            to_item(
                "work_order_releases_item",
                "ReleaseSubjectItem",
                "Release",
                &[bind("expected_revision", "expected_revision")],
            ),
            to_item(
                "work_order_close_completes_item",
                "CloseSubjectItemCompleted",
                "CloseCompleted",
                &close_bindings,
            ),
            to_item(
                "work_order_close_fails_item",
                "CloseSubjectItemFailed",
                "CloseFailed",
                &close_bindings,
            ),
            to_item(
                "work_order_close_cancels_item",
                "CloseSubjectItemCancelled",
                "CloseCancelled",
                &close_bindings,
            ),
            route(
                "work_order_item_close_stops_attention",
                "workgraph",
                "Closed",
                "attention",
                RouteTargetKind::Input,
                "Stop",
                &stop_bindings,
            ),
            route(
                "work_order_stops_attention",
                "order",
                "StopSubjectAttention",
                "attention",
                RouteTargetKind::Input,
                "Stop",
                &stop_bindings,
            ),
        ],
        route_target_selectors: vec![],
        driver: None,
        transaction_plans: vec![
            transaction_plan(
                "transactional_order_accept_moves_item",
                "accept_work_order",
                "an accepted order and what its accept does to the subject item commit together: the order's step, and for an assignment the new item claimed by the acceptor under the holder lease the order's terms state (its Created and Claimed events, its parent edge), for a transfer the item released and claimed at its pinned revision with every running attention binding of it stopped at the revision read; production fan-out applies the stop per binding",
                "WorkGraphStore::commit_order_step",
                &[
                    "work_order_assign_creates_item",
                    "work_order_item_create_binds_admission",
                    "work_order_accept_claims_item",
                    "work_order_releases_item",
                    "work_order_stops_attention",
                ],
            ),
            transaction_plan(
                "transactional_order_close_closes_item",
                "close_work_order",
                "a holder's closure and the terminal close of its subject item commit together, with every running attention binding of the item stopped at the revision read; production fan-out applies the stop per binding",
                "WorkGraphStore::commit_order_step",
                &[
                    "work_order_close_completes_item",
                    "work_order_close_fails_item",
                    "work_order_close_cancels_item",
                    "work_order_item_close_stops_attention",
                ],
            ),
            transaction_plan(
                "transactional_order_sever_releases_item",
                "sever_work_order",
                "a sever at a seat end and the release of the gone holder's claim commit together, with every running attention binding of the item stopped at the revision read, while the host's answers are held (`commit_order_step_while` runs this same commit under the hold); production fan-out applies the stop per binding",
                "WorkGraphStore::commit_order_step",
                &["work_order_releases_item", "work_order_stops_attention"],
            ),
        ],
        actor_priorities: vec![],
        scheduler_rules: vec![],
        invariants,
        witnesses: vec![
            work_order_assignment_witness(),
            work_order_closure_witness("Completed", "completes"),
            work_order_closure_witness("Failed", "fails"),
            work_order_closure_witness("Cancelled", "cancels"),
            work_order_sever_witness(),
            work_order_transfer_witness(),
        ],
        deep_domain_cardinality: 2,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        witness_domain_cardinality: 2,
        ci_limits: Some(default_ci_limits()),
        closed_world: true,
    }
}

fn work_order_variant(enum_name: &str, variant: &str) -> Expr {
    named_variant(enum_name, variant)
}

/// An offer of a proposed item by a principal of this graph, to a principal
/// (`to_member` false) or to a mob member on its seat and its apply.
fn work_order_offer_witness_input(to_member: bool) -> CompositionWitnessInput {
    let kind = |variant: &str| work_order_variant("WorkOrderPartyKind", variant);
    witness_input(
        "order",
        "Offer",
        vec![
            witness_field("offerer_bound", Expr::Bool(true)),
            witness_field("offerer_kind", kind("Principal")),
            witness_field("acceptor_is_offerer", Expr::Bool(false)),
            witness_field("now_utc_ms", Expr::U64(1)),
            witness_field("offer_expires_at_utc_ms", Expr::None),
            witness_field("host_answers_installed", Expr::Bool(to_member)),
            witness_field("store_holds_steps", Expr::Bool(to_member)),
            witness_field(
                "offerer_standing",
                work_order_variant("WorkOrderStandingAnswer", "NotAsked"),
            ),
            witness_field(
                "acceptor_kind",
                kind(if to_member { "Member" } else { "Principal" }),
            ),
            witness_field(
                "acceptor_answer",
                work_order_variant(
                    "WorkOrderAcceptorAnswer",
                    if to_member { "Present" } else { "NotAsked" },
                ),
            ),
            witness_field(
                "acceptor_apply",
                work_order_variant(
                    "WorkOrderApplyAnswer",
                    if to_member {
                        "AppliedToAnsweredSeat"
                    } else {
                        "NotAsked"
                    },
                ),
            ),
            // The offerer's own checks were run and hold.
            witness_field(
                "item_preconditions",
                work_order_variant("WorkOrderItemPreconditions", "Hold"),
            ),
        ],
    )
}

/// The acceptor accepts the assignment at the offer's version.
fn work_order_accept_witness_input(by_member: bool) -> CompositionWitnessInput {
    let standing = |variant: &str| work_order_variant("WorkOrderStandingAnswer", variant);
    witness_input(
        "order",
        "Accept",
        vec![
            witness_field(
                "actor",
                work_order_variant("WorkOrderActorRelation", "Acceptor"),
            ),
            witness_field("expected_version", Expr::U64(1)),
            witness_field("now_utc_ms", Expr::U64(1)),
            witness_field("host_answers_installed", Expr::Bool(by_member)),
            witness_field("store_holds_steps", Expr::Bool(by_member)),
            witness_field(
                "acceptor_standing",
                standing(if by_member { "Pinned" } else { "NotAsked" }),
            ),
            witness_field("offerer_standing", standing("NotAsked")),
            witness_field(
                "offered_subject",
                work_order_variant("WorkOrderOfferedSubject", "Proposed"),
            ),
            witness_field("subject_revision", Expr::U64(0)),
            // The item's own preconditions of the accept were run and hold.
            witness_field(
                "item_preconditions",
                work_order_variant("WorkOrderItemPreconditions", "Hold"),
            ),
        ],
    )
}

fn work_order_witness_limits() -> CompositionStateLimits {
    CompositionStateLimits {
        step_limit: 24,
        pending_input_limit: 8,
        pending_route_limit: 8,
        delivered_route_limit: 8,
        emitted_effect_limit: 16,
        seq_limit: 0,
        set_limit: 0,
        map_limit: 0,
    }
}

/// The transitions of a witness and their order: `steps` follow each other,
/// and the item the order creates binds its unkeyed admission identity
/// after the create, beside whatever else follows.
fn work_order_witness_order(
    steps: &[(&str, &str)],
) -> (
    Vec<CompositionWitnessTransition>,
    Vec<CompositionWitnessTransitionOrder>,
) {
    let mut transitions: Vec<_> = steps
        .iter()
        .map(|(machine, transition)| witness_transition(machine, transition))
        .collect();
    let mut order: Vec<_> = steps
        .windows(2)
        .map(|pair| CompositionWitnessTransitionOrder {
            earlier: witness_transition(pair[0].0, pair[0].1),
            later: witness_transition(pair[1].0, pair[1].1),
        })
        .collect();
    transitions.push(witness_transition("admission", "BindUnkeyed"));
    order.push(CompositionWitnessTransitionOrder {
        earlier: witness_transition("workgraph", "CreateOpen"),
        later: witness_transition("admission", "BindUnkeyed"),
    });
    (transitions, order)
}

/// A principal accepts an assignment: the proposed item is created and then
/// claimed, in that order, and no attention is stopped.
fn work_order_assignment_witness() -> CompositionWitness {
    let (expected_transitions, expected_transition_order) = work_order_witness_order(&[
        ("order", "OfferToPrincipal"),
        ("order", "AcceptAssignUnheld"),
        ("workgraph", "CreateOpen"),
        ("workgraph", "ClaimOpen"),
    ]);
    CompositionWitness {
        name: witness_id("accepted_assignment_creates_and_claims_item"),
        preload_inputs: vec![
            work_order_offer_witness_input(false),
            work_order_accept_witness_input(false),
        ],
        expected_routes: vec![
            route_id("work_order_assign_creates_item"),
            route_id("work_order_item_create_binds_admission"),
            route_id("work_order_accept_claims_item"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions,
        expected_transition_order,
        state_limits: work_order_witness_limits(),
    }
}

/// The holder of an accepted assignment closes it with `outcome`: the item
/// is closed that way at the revision its claim left it at, and the item's
/// own close stops the attention bound to it.
fn work_order_closure_witness(outcome: &str, verb: &str) -> CompositionWitness {
    let order_close = format!("CloseUnheld{outcome}");
    let item_close = format!("CloseInProgress{outcome}");
    let (expected_transitions, expected_transition_order) = work_order_witness_order(&[
        ("order", "OfferToPrincipal"),
        ("order", "AcceptAssignUnheld"),
        ("workgraph", "CreateOpen"),
        ("workgraph", "ClaimOpen"),
        ("order", order_close.as_str()),
        ("workgraph", item_close.as_str()),
        ("attention", "StopActive"),
    ]);
    CompositionWitness {
        name: witness_id(&format!("holders_closure_{verb}_item_and_stops_attention")),
        preload_inputs: vec![
            work_order_offer_witness_input(false),
            work_order_accept_witness_input(false),
            witness_input(
                "order",
                "Close",
                vec![
                    witness_field(
                        "actor",
                        work_order_variant("WorkOrderActorRelation", "Acceptor"),
                    ),
                    witness_field("expected_version", Expr::U64(2)),
                    witness_field("now_utc_ms", Expr::U64(1)),
                    witness_field(
                        "subject_item",
                        work_order_variant("WorkOrderSubjectItem", "InProgress"),
                    ),
                    witness_field(
                        "subject_claim",
                        work_order_variant("WorkOrderSubjectClaim", "Holder"),
                    ),
                    witness_field("claim_lease_expires_at_utc_ms", Expr::None),
                    witness_field("host_answers_installed", Expr::Bool(false)),
                    witness_field("store_holds_steps", Expr::Bool(false)),
                    witness_field(
                        "holder_standing",
                        work_order_variant("WorkOrderStandingAnswer", "NotAsked"),
                    ),
                    witness_field("outcome", work_order_variant("WorkOrderCloseKind", outcome)),
                    // Created at revision 1, claimed at 2.
                    witness_field("subject_revision", Expr::U64(2)),
                    // The item's own preconditions of the closure were run
                    // and hold.
                    witness_field(
                        "item_preconditions",
                        work_order_variant("WorkOrderItemPreconditions", "Hold"),
                    ),
                ],
            ),
        ],
        expected_routes: vec![
            route_id("work_order_assign_creates_item"),
            route_id("work_order_item_create_binds_admission"),
            route_id("work_order_accept_claims_item"),
            route_id(&format!("work_order_close_{verb}_item")),
            route_id("work_order_item_close_stops_attention"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions,
        expected_transition_order,
        state_limits: work_order_witness_limits(),
    }
}

/// A principal accepts a transfer of an item its offerer holds: the item
/// exists and is claimed by an owner before the order is offered (the
/// witness makes it so with the item's own inputs, naming the owner), and
/// the accepted transfer releases it at the revision the order pinned,
/// claims it at the next and stops the attention bound to it. The item is
/// created at revision 1, claimed at 2, released at 3 and claimed again at
/// 4: it ends in progress at revision 4, which no path reaches without both
/// acts of the transfer in their order.
fn work_order_transfer_witness() -> CompositionWitness {
    let transitions = [
        ("workgraph", "CreateOpen"),
        ("workgraph", "ClaimOpen"),
        ("order", "OfferToPrincipal"),
        ("order", "AcceptTransferUnheld"),
        ("workgraph", "ReleaseInProgress"),
        ("attention", "StopActive"),
        ("admission", "BindUnkeyed"),
    ];
    let before = |earlier: (&str, &str), later: (&str, &str)| CompositionWitnessTransitionOrder {
        earlier: witness_transition(earlier.0, earlier.1),
        later: witness_transition(later.0, later.1),
    };
    let mut accept = work_order_accept_witness_input(false);
    for field in &mut accept.fields {
        match field.field.as_str() {
            "offered_subject" => {
                field.expr = work_order_variant("WorkOrderOfferedSubject", "Existing");
            }
            // Created at revision 1, claimed by its owner at 2: the
            // revision the offer pinned.
            "subject_revision" => field.expr = Expr::U64(2),
            _ => {}
        }
    }
    CompositionWitness {
        name: witness_id("accepted_transfer_releases_claims_item_and_stops_attention"),
        preload_inputs: vec![
            witness_input(
                "workgraph",
                "CreateOpen",
                vec![
                    witness_field("due_at_utc_ms", Expr::None),
                    witness_field("not_before_utc_ms", Expr::None),
                    witness_field("snoozed_until_utc_ms", Expr::None),
                    witness_field(
                        "completion_policy",
                        named_variant("WorkCompletionPolicy", "SelfAttest"),
                    ),
                    witness_field("completion_supervisor_owner_key", Expr::None),
                    witness_field("completion_reviewer_quorum_threshold", Expr::None),
                    witness_field("unresolved_blocker_count", Expr::U64(0)),
                    witness_field(
                        "failed_child_join_policy",
                        named_variant("FailedChildJoinPolicy", "RequireSuccess"),
                    ),
                    witness_field(
                        "cancelled_child_join_policy",
                        named_variant("CancelledChildJoinPolicy", "RequireSuccess"),
                    ),
                    witness_field("admission_key", Expr::None),
                    witness_field("admission_request_digest", Expr::None),
                ],
            ),
            witness_input(
                "workgraph",
                "Claim",
                vec![
                    witness_field("expected_revision", Expr::U64(1)),
                    // The offerer's owner key: a structural record, spelled
                    // as the record's fields.
                    witness_field(
                        "owner_key",
                        Expr::MapLiteral(vec![
                            (
                                Expr::String("kind".into()),
                                Expr::String("Principal".into()),
                            ),
                            (Expr::String("id".into()), Expr::String("alpha".into())),
                        ]),
                    ),
                    witness_field("now_utc_ms", Expr::U64(1)),
                    witness_field("lease_expires_at_utc_ms", Expr::None),
                    witness_field("child_join_satisfied", Expr::Bool(true)),
                ],
            ),
            work_order_offer_witness_input(false),
            accept,
        ],
        expected_routes: vec![
            route_id("work_order_item_create_binds_admission"),
            route_id("work_order_releases_item"),
            route_id("work_order_accept_claims_item"),
            route_id("work_order_stops_attention"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![
            CompositionWitnessState {
                machine: mi_id("workgraph"),
                phase: Some(phase_id("InProgress")),
                fields: vec![witness_field("revision", Expr::U64(4))],
            },
            CompositionWitnessState {
                machine: mi_id("order"),
                phase: Some(phase_id("Accepted")),
                fields: vec![],
            },
        ],
        expected_transitions: transitions
            .iter()
            .map(|(machine, transition)| witness_transition(machine, transition))
            .collect(),
        expected_transition_order: vec![
            before(("workgraph", "CreateOpen"), ("workgraph", "ClaimOpen")),
            before(("workgraph", "CreateOpen"), ("admission", "BindUnkeyed")),
            before(
                ("order", "OfferToPrincipal"),
                ("order", "AcceptTransferUnheld"),
            ),
            before(
                ("order", "AcceptTransferUnheld"),
                ("workgraph", "ReleaseInProgress"),
            ),
            before(
                ("order", "AcceptTransferUnheld"),
                ("attention", "StopActive"),
            ),
        ],
        state_limits: work_order_witness_limits(),
    }
}

/// The offerer severs an accepted assignment whose holder, a mob member, is
/// gone: the host knows the pinned seat to have ended. The holder's claim is
/// released at the revision read, and the attention bound to the item is
/// stopped by the order's own effect: a release alone stops nothing.
fn work_order_sever_witness() -> CompositionWitness {
    // The release and the stop are two acts of one commit on two machines:
    // each follows the sever, and neither waits for the other.
    let (mut expected_transitions, mut expected_transition_order) = work_order_witness_order(&[
        ("order", "OfferToAppliedMember"),
        ("order", "AcceptAssignHeld"),
        ("workgraph", "CreateOpen"),
        ("workgraph", "ClaimOpen"),
        ("order", "SeverSeatEnded"),
        ("workgraph", "ReleaseInProgress"),
    ]);
    expected_transitions.push(witness_transition("attention", "StopActive"));
    expected_transition_order.push(CompositionWitnessTransitionOrder {
        earlier: witness_transition("order", "SeverSeatEnded"),
        later: witness_transition("attention", "StopActive"),
    });
    CompositionWitness {
        name: witness_id("sever_at_seat_end_releases_item_and_stops_attention"),
        preload_inputs: vec![
            work_order_offer_witness_input(true),
            work_order_accept_witness_input(true),
            witness_input(
                "order",
                "Sever",
                vec![
                    witness_field(
                        "actor",
                        work_order_variant("WorkOrderActorRelation", "Offerer"),
                    ),
                    witness_field(
                        "actor_kind",
                        work_order_variant("WorkOrderPartyKind", "Principal"),
                    ),
                    witness_field("operator_mark", Expr::Bool(false)),
                    witness_field("expected_version", Expr::U64(2)),
                    witness_field("now_utc_ms", Expr::U64(1)),
                    witness_field(
                        "subject_item",
                        work_order_variant("WorkOrderSubjectItem", "InProgress"),
                    ),
                    witness_field(
                        "subject_claim",
                        work_order_variant("WorkOrderSubjectClaim", "Holder"),
                    ),
                    witness_field("claim_lease_expires_at_utc_ms", Expr::None),
                    witness_field("host_answers_installed", Expr::Bool(true)),
                    witness_field("store_holds_steps", Expr::Bool(true)),
                    witness_field(
                        "holder_seat_end",
                        work_order_variant("WorkOrderSeatEndAnswer", "Ended"),
                    ),
                    witness_field(
                        "asker_standing",
                        work_order_variant("WorkOrderStandingAnswer", "NotAsked"),
                    ),
                    // Created at revision 1, claimed at 2.
                    witness_field("subject_revision", Expr::U64(2)),
                ],
            ),
        ],
        expected_routes: vec![
            route_id("work_order_assign_creates_item"),
            route_id("work_order_item_create_binds_admission"),
            route_id("work_order_accept_claims_item"),
            route_id("work_order_releases_item"),
            route_id("work_order_stops_attention"),
        ],
        expected_scheduler_rules: vec![],
        expected_states: vec![],
        expected_transitions,
        expected_transition_order,
        state_limits: work_order_witness_limits(),
    }
}
