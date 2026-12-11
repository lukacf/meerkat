use std::collections::{BTreeMap, BTreeSet};

use meerkat_machine_schema::identity::{
    EffectVariantId, EnumTypeId, EnumVariantId, FieldId, InputVariantId, MachineId, NamedTypeId,
    PhaseId, SignalVariantId, TransitionId,
};
use meerkat_machine_schema::{
    EffectEmit, Expr, HelperSchema, MachineSchema, NamedTypeBinding, Quantifier,
    ResolvedNamedTypeBinding, RouteVariantId, RustTypeAtom, TransitionSchema, TriggerMatch,
    TypePathEnumPayloadAtom, TypePathEnumStructuralVariant, TypePathStructField,
    TypePathStructFieldAtom, TypeRef, TypedMachineSchema, TypedRecordBinding, TypedRecordMetadata,
    Update,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

const TOOL_PROVENANCE_TYPE: &str = "ToolProvenance";
const TOOL_VISIBILITY_WITNESS_TYPE: &str = "ToolVisibilityWitness";

/// Native helpers this test oracle implements, each with the number of
/// arguments it takes.
///
/// [`GeneratedMachineKernel`] dispatches every native helper call through
/// this table: a helper it does not list is refused as unknown, and a call
/// with another argument count is refused before the helper's arm runs. The
/// `native_helper_arity` integration test checks every native helper call in
/// every canonical machine schema against it, so a DSL call site and this
/// oracle cannot disagree on a helper's arity unnoticed.
pub const KERNEL_NATIVE_HELPERS: &[(&str, usize)] = &[
    ("meerkat_machine_session_id_matches_string", 2),
    (
        "meerkat_machine_live_bridge_authority_rows_without_operation",
        3,
    ),
    (
        "meerkat_machine_live_bridge_authorities_without_operation",
        3,
    ),
    ("meerkat_machine_run_contributor_count", 3),
    ("meerkat_machine_run_contributor_limit", 0),
    ("mob_machine_external_peer_identity_absent", 2),
    ("mob_machine_member_peer_endpoint_peer_id", 1),
    ("mob_machine_host_id_matches_peer_id", 2),
    ("mob_machine_identity_has_session_binding", 2),
    ("mob_machine_next_respawn_generation", 2),
    ("mob_machine_next_minted_generation", 3),
    ("mob_machine_u64_is_exact_successor", 2),
    ("mob_machine_optional_u64_is_exact_successor", 2),
    ("mob_machine_members_to_spawn", 5),
    ("mob_machine_members_to_retire", 5),
    ("mob_machine_fresh_rotation_sessions", 2),
    ("mob_machine_placed_cleanup_absent_for_identity", 2),
    ("mob_machine_placed_kickoff_custody_absent_for_host", 3),
    ("mob_machine_placed_cleanup_obligation", 7),
    ("mob_machine_host_binding_generation_tombstone", 2),
    ("mob_machine_instruction_widest_snapshot_slots", 2),
    ("mob_machine_instruction_widest_snapshot_active_bytes", 4),
    ("mob_machine_instruction_write_snapshot_slots", 5),
    ("mob_machine_instruction_write_snapshot_active_bytes", 8),
    ("session_document_instruction_slot_after_set", 3),
    ("session_document_instruction_active_bytes", 2),
    ("session_document_instruction_active_slots", 2),
    ("session_document_activation_retired_after", 2),
];

const PLACED_CUSTODY_GAP: &str = "placed-member custody predicate on runtime-internal inputs and \
     signals; the Mob parity probes place no member, so no audited row reaches it";
const FLOW_REDUCER_GAP: &str = "flow run or frame reducer fold on runtime-internal flow inputs; \
     the RunFlow arm the Mob parity audit drives calls none of them";
const MEMBER_PEER_GAP: &str = "member peer registration or migration fold on runtime-internal \
     inputs and signals no Mob parity probe drives";
const PEER_BOOKKEEPING_GAP: &str = "wiring or external-peer bookkeeping on retire, respawn and \
     repair arms no Mob parity probe triggers";
const OWNED_EDGE_GAP: &str = "owned identity edge bookkeeping on identity change, removal and \
     recovery inputs and signals no Mob parity probe drives";
const COORDINATION_GAP: &str =
    "mob coordination lease predicate on coordination inputs no Mob parity probe drives";
const MEERKAT_PEER_DIRECTORY_GAP: &str = "MeerkatMachine peer-directory predicate; the oracle \
     refuses `unknown helper` on any row that reaches it";
const INVARIANT_ONLY_GAP: &str = "predicate of a state invariant only; the oracle evaluates no \
     invariant, so no transition row reaches it";

/// Native helpers that canonical machine schemas call and this test oracle
/// does not implement, each with the reason it is still missing.
///
/// A transition that reaches one of them is refused with `unknown helper`,
/// so a row that depends on it is visibly blind, never a silent pass. The
/// `native_helper_arity` integration test fails when a listed helper is
/// implemented or no longer called, and when a canonical schema calls a
/// native helper that is in neither this list nor [`KERNEL_NATIVE_HELPERS`].
pub const KERNEL_UNIMPLEMENTED_NATIVE_HELPERS: &[(&str, &str)] = &[
    // Reached by the Mob parity audit: these rows are kernel-blind today.
    (
        "mob_machine_adaptive_lifecycle_drained",
        "guard of Stop, Complete, Reset, Destroy, Shutdown and RetireAll; the Mob parity audit \
         reaches it in every probed phase, so those rows are kernel-blind until it is implemented",
    ),
    (
        "mob_machine_session_bound_live_runtime_ids_match",
        "guard of SubscribeAllAgentEvents and SubscribeMobEvents; the Mob parity audit reaches it \
         in every probed phase",
    ),
    (
        "mob_machine_external_peer_key_matches_edge",
        "first guard of the WireExternalPeer and UnwireExternalPeer arms; the Mob parity audit \
         reaches it in Running",
    ),
    (
        "mob_machine_wiring_edge_a",
        "edge endpoint projection in the WireMembers and WireMembersWithTrust guards; the Mob \
         parity audit reaches it on WireMembers in Running",
    ),
    (
        "mob_machine_wiring_edge_matches_members",
        "WireMembersWithTrust guard; the Mob parity audit reaches it in Running",
    ),
    // On a probed input's arms, behind a guard the audit's projected
    // pre-state fails first.
    (
        "mob_machine_wiring_edge_b",
        "edge endpoint projection next to mob_machine_wiring_edge_a in the WireMembers guards; \
         reached once mob_machine_wiring_edge_a is implemented",
    ),
    (
        "mob_machine_external_peer_edge_local",
        "local-member projection in the WireExternalPeer and UnwireExternalPeer guards, after \
         the key check",
    ),
    (
        "mob_machine_external_peer_edge_peer_id",
        "peer id projection in the WireExternalPeer and UnwireExternalPeer trust effects",
    ),
    (
        "mob_machine_member_peer_overlay",
        "AuthorizeMemberPeerOverlay effect payload, behind identity_present",
    ),
    (
        "mob_machine_member_peer_overlay_complete",
        "AuthorizeMemberPeerOverlay guard behind identity_present",
    ),
    (
        "mob_machine_member_peer_overlay_peer_ids_unique",
        "AuthorizeMemberPeerOverlay guard behind identity_present",
    ),
    // No Mob parity probe triggers an arm that calls these.
    (
        "mob_machine_adaptive_run_custody_drained",
        "adaptive-run custody guard on runtime-internal adaptive inputs no Mob parity probe drives",
    ),
    ("mob_machine_remote_turn_custody_admits", PLACED_CUSTODY_GAP),
    (
        "mob_machine_placed_completion_obligation_well_formed",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_placed_completion_custody_admits",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_placed_kickoff_obligation_well_formed",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_finalized_placed_kickoff_recovery_well_formed",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_placed_kickoff_correlation_available",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_placed_kickoff_custody_absent_for_identity",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_remote_turn_input_id_available_to_kickoff",
        PLACED_CUSTODY_GAP,
    ),
    (
        "mob_machine_member_peer_id_available_for_identity",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_has_no_external_peer_edges",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_prior_peer_endpoints_after_migration",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_endpoint_migration_cleanup_peer_id",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_peer_overlay_without_identity",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_peer_overlay_without_identity_complete",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_member_peer_overlay_without_identity_peer_ids_unique",
        MEMBER_PEER_GAP,
    ),
    (
        "mob_machine_external_peer_edge_has_matching_key",
        PEER_BOOKKEEPING_GAP,
    ),
    (
        "mob_machine_external_peer_edges_by_key_without_identity",
        PEER_BOOKKEEPING_GAP,
    ),
    (
        "mob_machine_external_peer_edges_without_identity",
        PEER_BOOKKEEPING_GAP,
    ),
    (
        "mob_machine_external_peer_key_matches_local",
        PEER_BOOKKEEPING_GAP,
    ),
    (
        "mob_machine_wiring_edge_contains_identity",
        PEER_BOOKKEEPING_GAP,
    ),
    ("mob_machine_wiring_contains_pair", PEER_BOOKKEEPING_GAP),
    (
        "mob_machine_wiring_edges_without_identity",
        PEER_BOOKKEEPING_GAP,
    ),
    ("mob_machine_wiring_edge_other", OWNED_EDGE_GAP),
    ("mob_machine_owned_edges_without_identity", OWNED_EDGE_GAP),
    ("mob_machine_run_step_status_after_set", FLOW_REDUCER_GAP),
    (
        "mob_machine_run_step_status_after_cancel_unfinished",
        FLOW_REDUCER_GAP,
    ),
    ("mob_machine_run_step_bool_after_set", FLOW_REDUCER_GAP),
    (
        "mob_machine_run_step_condition_result_after_set",
        FLOW_REDUCER_GAP,
    ),
    ("mob_machine_run_step_u64_after_set", FLOW_REDUCER_GAP),
    ("mob_machine_run_step_u64_after_increment", FLOW_REDUCER_GAP),
    (
        "mob_machine_run_retry_count_after_increment",
        FLOW_REDUCER_GAP,
    ),
    ("mob_machine_frame_node_bool_after_set", FLOW_REDUCER_GAP),
    (
        "mob_machine_frame_node_status_after_admit",
        FLOW_REDUCER_GAP,
    ),
    (
        "mob_machine_frame_ready_queue_after_admit",
        FLOW_REDUCER_GAP,
    ),
    (
        "mob_machine_frame_node_status_after_terminal",
        FLOW_REDUCER_GAP,
    ),
    (
        "mob_machine_frame_ready_queue_after_terminal",
        FLOW_REDUCER_GAP,
    ),
    (
        "mob_machine_step_status_from_frame_node_status",
        FLOW_REDUCER_GAP,
    ),
    ("mob_coordination_work_intent_unexpired", COORDINATION_GAP),
    (
        "mob_coordination_resource_claim_unexpired",
        COORDINATION_GAP,
    ),
    (
        "mob_coordination_resource_claim_active_at",
        COORDINATION_GAP,
    ),
    (
        "mob_coordination_resource_claim_inactive_at",
        COORDINATION_GAP,
    ),
    (
        "meerkat_peer_endpoint_set_cardinality_matches",
        MEERKAT_PEER_DIRECTORY_GAP,
    ),
    (
        "meerkat_peer_endpoint_set_contains_peer_id",
        MEERKAT_PEER_DIRECTORY_GAP,
    ),
    (
        "meerkat_peer_endpoint_option_peer_id_matches",
        MEERKAT_PEER_DIRECTORY_GAP,
    ),
    (
        "meerkat_peer_endpoint_peer_id_matches",
        MEERKAT_PEER_DIRECTORY_GAP,
    ),
    (
        "meerkat_peer_endpoint_set_peer_ids_unique",
        MEERKAT_PEER_DIRECTORY_GAP,
    ),
    (
        "runtime_delivery_recipient_outcomes_after_set",
        "RuntimeDeliveryMachine recipient-outcome fold; the oracle refuses `unknown helper` on \
         any row that reaches it",
    ),
    // Added after 0.9.19, at the end: the released entries above keep their
    // places.
    (
        "mob_machine_member_peer_id_ownership_is_global",
        INVARIANT_ONLY_GAP,
    ),
    (
        "mob_machine_live_member_peer_ids_are_unique",
        INVARIANT_ONLY_GAP,
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum KernelValue {
    // Some is represented by a one-entry Map. Derived ordering must put
    // None below it to match Rust Option, including nested collection values.
    // The separately tagged KernelValueRepr owns the serialization format.
    None,
    Bool(bool),
    U64(u64),
    String(String),
    Named {
        type_name: meerkat_machine_schema::identity::NamedTypeId,
        value: Box<KernelValue>,
    },
    NamedVariant {
        enum_name: EnumTypeId,
        variant: EnumVariantId,
    },
    Seq(Vec<KernelValue>),
    Set(BTreeSet<KernelValue>),
    Map(BTreeMap<KernelValue, KernelValue>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum KernelValueRepr {
    Bool {
        value: bool,
    },
    U64 {
        value: u64,
    },
    String {
        value: String,
    },
    Named {
        type_name: meerkat_machine_schema::identity::NamedTypeId,
        value: Box<KernelValue>,
    },
    NamedVariant {
        enum_name: EnumTypeId,
        variant: EnumVariantId,
    },
    Seq {
        items: Vec<KernelValue>,
    },
    Set {
        items: Vec<KernelValue>,
    },
    Map {
        entries: Vec<(KernelValue, KernelValue)>,
    },
    None,
}

impl From<&KernelValue> for KernelValueRepr {
    fn from(value: &KernelValue) -> Self {
        match value {
            KernelValue::Bool(value) => Self::Bool { value: *value },
            KernelValue::U64(value) => Self::U64 { value: *value },
            KernelValue::String(value) => Self::String {
                value: value.clone(),
            },
            KernelValue::Named { type_name, value } => Self::Named {
                type_name: type_name.clone(),
                value: value.clone(),
            },
            KernelValue::NamedVariant { enum_name, variant } => Self::NamedVariant {
                enum_name: enum_name.clone(),
                variant: variant.clone(),
            },
            KernelValue::Seq(values) => Self::Seq {
                items: values.clone(),
            },
            KernelValue::Set(values) => Self::Set {
                items: values.iter().cloned().collect(),
            },
            KernelValue::Map(values) => Self::Map {
                entries: values
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            },
            KernelValue::None => Self::None,
        }
    }
}

impl From<KernelValueRepr> for KernelValue {
    fn from(value: KernelValueRepr) -> Self {
        match value {
            KernelValueRepr::Bool { value } => Self::Bool(value),
            KernelValueRepr::U64 { value } => Self::U64(value),
            KernelValueRepr::String { value } => Self::String(value),
            KernelValueRepr::Named { type_name, value } => Self::Named { type_name, value },
            KernelValueRepr::NamedVariant { enum_name, variant } => {
                Self::NamedVariant { enum_name, variant }
            }
            KernelValueRepr::Seq { items } => Self::Seq(items),
            KernelValueRepr::Set { items } => Self::Set(items.into_iter().collect()),
            KernelValueRepr::Map { entries } => Self::Map(entries.into_iter().collect()),
            KernelValueRepr::None => Self::None,
        }
    }
}

impl Serialize for KernelValue {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        KernelValueRepr::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for KernelValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(KernelValueRepr::deserialize(deserializer)?.into())
    }
}

fn option_some(value: KernelValue) -> KernelValue {
    KernelValue::Map(BTreeMap::from([(
        KernelValue::String("value".to_string()),
        value,
    )]))
}

fn option_map_matches_inner(
    schema: &impl KernelTypeContext,
    value: &KernelValue,
    inner_ty: &TypeRef,
) -> bool {
    let KernelValue::Map(entries) = value else {
        return false;
    };
    if entries.len() != 1 {
        return false;
    }
    let Some(inner) = entries.get(&KernelValue::String("value".to_string())) else {
        return false;
    };
    value_matches_type(schema, inner, inner_ty)
}

fn string_key(value: &str) -> KernelValue {
    KernelValue::String(value.to_string())
}

fn named_value_type_is(type_name: &NamedTypeId, expected: &str) -> bool {
    type_name.as_str() == expected
}

fn tool_provenance_matches(schema: &impl KernelTypeContext, value: &KernelValue) -> bool {
    let Ok(type_name) = NamedTypeId::parse(TOOL_PROVENANCE_TYPE) else {
        return false;
    };
    if !matches!(
        named_type_atom(schema, &type_name),
        Some(meerkat_machine_schema::RustTypeAtom::TypePathStruct { .. })
    ) {
        return false;
    }

    let ty = TypeRef::Named(type_name.clone());
    match value {
        KernelValue::Named {
            type_name: value_type,
            ..
        } if value_type == &type_name => value_matches_type(schema, value, &ty),
        KernelValue::Map(_) => value_matches_type(
            schema,
            &KernelValue::Named {
                type_name,
                value: Box::new(value.clone()),
            },
            &ty,
        ),
        _ => false,
    }
}

fn type_path_field_presence_set_matches(
    schema: &impl KernelTypeContext,
    name: &NamedTypeId,
    fields: &[FieldId],
    value: &KernelValue,
) -> bool {
    if name.as_str() == TOOL_VISIBILITY_WITNESS_TYPE {
        return tool_visibility_witness_matches(schema, fields, value);
    }

    let KernelValue::Map(values) = value else {
        return false;
    };
    values.keys().all(|key| match key {
        KernelValue::String(key) => fields.iter().any(|field| field.as_str() == key),
        _ => false,
    })
}

fn tool_visibility_witness_matches(
    schema: &impl KernelTypeContext,
    allowed_fields: &[FieldId],
    value: &KernelValue,
) -> bool {
    let KernelValue::Map(fields) = value else {
        return false;
    };

    fields.iter().all(|(key, value)| match key {
        KernelValue::String(key)
            if key == "last_seen_provenance"
                && allowed_fields
                    .iter()
                    .any(|field| field.as_str() == "last_seen_provenance") =>
        {
            tool_provenance_matches(schema, value)
        }
        _ => false,
    })
}

fn tool_visibility_witness_identity_len(
    schema: &impl KernelTypeContext,
    value: &KernelValue,
) -> Option<usize> {
    let value = match value {
        KernelValue::Named { type_name, value }
            if named_value_type_is(type_name, TOOL_VISIBILITY_WITNESS_TYPE) =>
        {
            value.as_ref()
        }
        other => other,
    };
    let KernelValue::Map(fields) = value else {
        return None;
    };

    let mut len = 0;
    if matches!(
        fields.get(&string_key("last_seen_provenance")),
        Some(provenance) if tool_provenance_matches(schema, provenance)
    ) {
        len += 1;
    }
    Some(len)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelState {
    pub phase: PhaseId,
    pub fields: BTreeMap<FieldId, KernelValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelInput {
    pub variant: InputVariantId,
    pub fields: BTreeMap<FieldId, KernelValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelSignal {
    pub variant: SignalVariantId,
    pub fields: BTreeMap<FieldId, KernelValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelEffect {
    pub variant: EffectVariantId,
    pub fields: BTreeMap<FieldId, KernelValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionOutcome {
    pub transition: TransitionId,
    pub next_state: KernelState,
    pub effects: Vec<KernelEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransitionRefusal {
    #[error("unknown input variant `{variant}` for machine `{machine}`")]
    UnknownInputVariant {
        machine: MachineId,
        variant: InputVariantId,
    },
    #[error("unknown signal variant `{variant}` for machine `{machine}`")]
    UnknownSignalVariant {
        machine: MachineId,
        variant: SignalVariantId,
    },
    #[error("invalid input payload for machine `{machine}` variant `{variant}`: {reason}")]
    InvalidInputPayload {
        machine: MachineId,
        variant: InputVariantId,
        reason: String,
    },
    #[error("invalid signal payload for machine `{machine}` variant `{variant}`: {reason}")]
    InvalidSignalPayload {
        machine: MachineId,
        variant: SignalVariantId,
        reason: String,
    },
    #[error(
        "no matching transition for machine `{machine}` in phase `{phase}` on `{}`",
        .trigger.as_str()
    )]
    NoMatchingTransition {
        machine: MachineId,
        phase: PhaseId,
        trigger: RouteVariantId,
    },
    #[error(
        "ambiguous transitions for machine `{machine}` in phase `{phase}` on `{}`: {transitions:?}",
        .trigger.as_str()
    )]
    AmbiguousTransition {
        machine: MachineId,
        phase: PhaseId,
        trigger: RouteVariantId,
        transitions: Vec<TransitionId>,
    },
    #[error("evaluation error in machine `{machine}` transition `{transition}`: {reason}")]
    EvaluationError {
        machine: MachineId,
        transition: TransitionId,
        reason: String,
    },
}

#[derive(Clone)]
pub struct GeneratedMachineKernel {
    context: KernelSchemaContext,
}

impl std::fmt::Debug for GeneratedMachineKernel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = formatter.debug_struct("GeneratedMachineKernel");
        debug.field("schema", &self.context.schema);
        if let Some(records) = &self.context.typed_records {
            debug.field("typed_records", records);
        }
        debug.finish()
    }
}

/// A typed engine never separates the transition components from the record
/// definitions that give its named values their shape. The materialized schema
/// is private and is used only for the unchanged transition structure.
#[derive(Debug, Clone)]
struct KernelSchemaContext {
    schema: MachineSchema,
    typed_records: Option<TypedRecordMetadata>,
}

/// The legacy schema is itself an empty-record context. Keeping this interface
/// private lets existing oracle helpers use their old inputs without allowing a
/// typed caller to discard its record definitions.
trait KernelTypeContext {
    fn legacy_schema(&self) -> &MachineSchema;

    fn record_binding(&self, name: &NamedTypeId) -> Option<&TypedRecordBinding>;
}

impl KernelTypeContext for MachineSchema {
    fn legacy_schema(&self) -> &MachineSchema {
        self
    }

    fn record_binding(&self, _name: &NamedTypeId) -> Option<&TypedRecordBinding> {
        None
    }
}

impl KernelTypeContext for KernelSchemaContext {
    fn legacy_schema(&self) -> &MachineSchema {
        &self.schema
    }

    fn record_binding(&self, name: &NamedTypeId) -> Option<&TypedRecordBinding> {
        self.typed_records.as_ref()?.get(name)
    }
}

impl KernelSchemaContext {
    fn typed(schema: TypedMachineSchema) -> Self {
        let typed_records = schema.record_metadata().clone();
        let view = schema.view();
        let named_types = view
            .named_types
            .into_iter()
            .map(|binding| match binding {
                ResolvedNamedTypeBinding::Legacy(binding) => binding.clone(),
                ResolvedNamedTypeBinding::Record { name, binding } => NamedTypeBinding {
                    name: name.clone(),
                    // Only a private marker for structural-kind checks. Recursive
                    // defaults, binding resolution and matching use typed_records.
                    rust: RustTypeAtom::TypePathStruct {
                        path: binding.path.clone(),
                        fields: Vec::new(),
                    },
                },
            })
            .collect();
        Self {
            schema: MachineSchema {
                machine: view.machine.clone(),
                version: view.version,
                rust: view.rust.clone(),
                state: view.state.clone(),
                inputs: view.inputs.clone(),
                surface_only_inputs: view.surface_only_inputs.clone(),
                runtime_internal_inputs: view.runtime_internal_inputs.clone(),
                tlc_representative_inputs: view.tlc_representative_inputs.clone(),
                signals: view.signals.clone(),
                effects: view.effects.clone(),
                helpers: view.helpers.clone(),
                derived: view.derived.clone(),
                command_plans: view.command_plans.clone(),
                invariants: view.invariants.clone(),
                transitions: view.transitions.clone(),
                effect_dispositions: view.effect_dispositions.clone(),
                named_types,
                ci_step_limit: view.ci_step_limit,
                tlc_model: view.tlc_model.clone(),
                deep_domain_overrides: view.deep_domain_overrides.clone(),
                input_field_domains: view.input_field_domains.clone(),
            },
            typed_records: Some(typed_records),
        }
    }
}

#[allow(dead_code)]
pub(crate) type RawValue = KernelValue;
#[allow(dead_code)]
pub(crate) type RawState = KernelState;
#[allow(dead_code)]
pub(crate) type RawInput = KernelInput;
#[allow(dead_code)]
pub(crate) type RawSignal = KernelSignal;
#[allow(dead_code)]
pub(crate) type RawEffect = KernelEffect;
#[allow(dead_code)]
pub(crate) type RawOutcome = TransitionOutcome;
#[allow(dead_code)]
pub(crate) type RawRefusal = TransitionRefusal;

impl GeneratedMachineKernel {
    #[must_use]
    pub fn new(schema: MachineSchema) -> Self {
        Self {
            context: KernelSchemaContext {
                schema,
                typed_records: None,
            },
        }
    }

    /// Build the opt-in oracle from an already validated typed schema.
    ///
    /// Record metadata is retained for every recursive type operation. The
    /// legacy [`Self::new`] constructor keeps its original value comparisons
    /// and string-shaped bindings.
    #[must_use]
    pub fn new_typed(schema: TypedMachineSchema) -> Self {
        Self {
            context: KernelSchemaContext::typed(schema),
        }
    }

    /// The typed default this kernel gives `ty`: what [`Self::initial_state`]
    /// seeds a state field with before its declared initializer runs (the
    /// first declared variant of a closed enum, `None`, an empty collection,
    /// zero, false or the empty string, wrapped in its named type).
    #[must_use]
    pub fn default_value(&self, ty: &TypeRef) -> KernelValue {
        self.default_value_for_type(ty)
    }

    pub fn initial_state(&self) -> Result<KernelState, TransitionRefusal> {
        let helper_transition = helper_transition_id();
        let mut state = KernelState {
            phase: self.context.schema.state.init.phase.clone(),
            fields: self
                .context
                .schema
                .state
                .fields
                .iter()
                .map(|field| (field.name.clone(), self.default_value_for_type(&field.ty)))
                .collect(),
        };

        for init in &self.context.schema.state.init.fields {
            let value = self.eval_expr(&state, &BTreeMap::new(), &init.expr, &helper_transition)?;
            state.fields.insert(init.field.clone(), value);
        }

        self.validate_state_fields(&state, &helper_transition)?;
        Ok(state)
    }

    pub fn transition(
        &self,
        state: &KernelState,
        input: &KernelInput,
    ) -> Result<TransitionOutcome, TransitionRefusal> {
        let trigger = RouteVariantId::Input(input.variant.clone());
        self.transition_with_trigger(state, &trigger, &input.fields)
    }

    pub fn transition_signal(
        &self,
        state: &KernelState,
        signal: &KernelSignal,
    ) -> Result<TransitionOutcome, TransitionRefusal> {
        let trigger = RouteVariantId::Signal(signal.variant.clone());
        self.transition_with_trigger(state, &trigger, &signal.fields)
    }

    fn transition_with_trigger(
        &self,
        state: &KernelState,
        trigger: &RouteVariantId,
        fields: &BTreeMap<FieldId, KernelValue>,
    ) -> Result<TransitionOutcome, TransitionRefusal> {
        let trigger_variant = match trigger {
            RouteVariantId::Input(variant) => self
                .context
                .schema
                .inputs
                .variant_named(variant.as_str())
                .map_err(|_| TransitionRefusal::UnknownInputVariant {
                    machine: self.context.schema.machine.clone(),
                    variant: variant.clone(),
                })?,
            RouteVariantId::Signal(variant) => self
                .context
                .schema
                .signals
                .variant_named(variant.as_str())
                .map_err(|_| TransitionRefusal::UnknownSignalVariant {
                    machine: self.context.schema.machine.clone(),
                    variant: variant.clone(),
                })?,
        };

        for field in &trigger_variant.fields {
            let Some(value) = fields.get(&field.name) else {
                return Err(
                    self.payload_refusal(trigger, format!("missing field `{}`", field.name))
                );
            };
            if !self.value_matches_type(value, &field.ty) {
                return Err(self.payload_refusal(
                    trigger,
                    format!("field `{}` does not match declared type", field.name),
                ));
            }
        }

        self.validate_state_fields(state, &helper_transition_id())?;

        let mut matches = Vec::new();
        for transition in &self.context.schema.transitions {
            if !transition.from.iter().any(|phase| phase == &state.phase) {
                continue;
            }
            if !trigger_match_matches(&transition.on, trigger) {
                continue;
            }

            let mut bindings = BTreeMap::new();
            let mut malformed = false;
            for binding in transition.on.bindings() {
                let Some(value) = fields.get(binding) else {
                    malformed = true;
                    break;
                };
                bindings.insert(binding.as_str().to_owned(), value.clone());
            }
            if malformed {
                return Err(self.payload_refusal(
                    trigger,
                    "transition binding missing from payload".to_string(),
                ));
            }

            let guards_hold = transition.guards.iter().try_fold(true, |acc, guard| {
                if !acc {
                    return Ok::<bool, TransitionRefusal>(false);
                }
                let value = self.eval_expr(state, &bindings, &guard.expr, &transition.name)?;
                let as_bool =
                    value
                        .as_bool()
                        .map_err(|reason| TransitionRefusal::EvaluationError {
                            machine: self.context.schema.machine.clone(),
                            transition: transition.name.clone(),
                            reason: format!("guard `{}` {reason}", guard.name),
                        })?;
                Ok::<bool, TransitionRefusal>(acc && as_bool)
            })?;

            if guards_hold {
                matches.push((transition, bindings));
            }
        }

        match matches.len() {
            0 => Err(TransitionRefusal::NoMatchingTransition {
                machine: self.context.schema.machine.clone(),
                phase: state.phase.clone(),
                trigger: trigger.clone(),
            }),
            1 => {
                let Some((transition, bindings)) = matches.pop() else {
                    return Err(TransitionRefusal::NoMatchingTransition {
                        machine: self.context.schema.machine.clone(),
                        phase: state.phase.clone(),
                        trigger: trigger.clone(),
                    });
                };
                self.apply_transition(state, transition, &bindings)
            }
            _ => Err(TransitionRefusal::AmbiguousTransition {
                machine: self.context.schema.machine.clone(),
                phase: state.phase.clone(),
                trigger: trigger.clone(),
                transitions: matches
                    .iter()
                    .map(|(transition, _)| transition.name.clone())
                    .collect(),
            }),
        }
    }

    fn payload_refusal(&self, trigger: &RouteVariantId, reason: String) -> TransitionRefusal {
        match trigger {
            RouteVariantId::Input(variant) => TransitionRefusal::InvalidInputPayload {
                machine: self.context.schema.machine.clone(),
                variant: variant.clone(),
                reason,
            },
            RouteVariantId::Signal(variant) => TransitionRefusal::InvalidSignalPayload {
                machine: self.context.schema.machine.clone(),
                variant: variant.clone(),
                reason,
            },
        }
    }

    fn apply_transition(
        &self,
        state: &KernelState,
        transition: &TransitionSchema,
        bindings: &BTreeMap<String, KernelValue>,
    ) -> Result<TransitionOutcome, TransitionRefusal> {
        let mut next_state = state.clone();
        for update in &transition.updates {
            self.apply_update(&mut next_state, bindings, update, &transition.name)?;
        }
        next_state.phase = transition.to.clone();
        self.validate_state_fields(&next_state, &transition.name)?;

        let mut effects = Vec::new();
        for effect in &transition.emit {
            effects.push(self.render_effect(&next_state, bindings, effect, &transition.name)?);
        }

        Ok(TransitionOutcome {
            transition: transition.name.clone(),
            next_state,
            effects,
        })
    }

    pub fn evaluate_helper(
        &self,
        state: &KernelState,
        helper_name: &str,
        args: &BTreeMap<FieldId, KernelValue>,
    ) -> Result<KernelValue, TransitionRefusal> {
        let helper_transition = helper_transition_id();
        let helper = self
            .context
            .schema
            .helpers
            .iter()
            .chain(self.context.schema.derived.iter())
            .find(|candidate| candidate.name == helper_name)
            .ok_or_else(|| TransitionRefusal::EvaluationError {
                machine: self.context.schema.machine.clone(),
                transition: helper_transition.clone(),
                reason: format!("unknown helper `{helper_name}`"),
            })?;

        let mut bindings = BTreeMap::new();
        for param in &helper.params {
            let Some(value) = args.get(&param.name) else {
                return Err(TransitionRefusal::EvaluationError {
                    machine: self.context.schema.machine.clone(),
                    transition: helper_transition.clone(),
                    reason: format!("missing helper arg `{}`", param.name),
                });
            };
            if !self.value_matches_type(value, &param.ty) {
                return Err(TransitionRefusal::EvaluationError {
                    machine: self.context.schema.machine.clone(),
                    transition: helper_transition.clone(),
                    reason: format!("helper arg `{}` does not match declared type", param.name),
                });
            }
            bindings.insert(param.name.as_str().to_owned(), value.clone());
        }

        let value = self.eval_helper_body(state, &bindings, helper, &helper_transition)?;
        self.validate_helper_return_value(helper, &value, &helper_transition)?;
        Ok(value)
    }

    fn render_effect(
        &self,
        state: &KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        effect: &EffectEmit,
        transition_name: &TransitionId,
    ) -> Result<KernelEffect, TransitionRefusal> {
        let mut fields = BTreeMap::new();
        for (name, expr) in &effect.fields {
            fields.insert(
                name.clone(),
                self.eval_expr(state, bindings, expr, transition_name)?,
            );
        }
        let effect = KernelEffect {
            variant: effect.variant.clone(),
            fields,
        };
        self.validate_effect_fields(&effect, transition_name)?;
        Ok(effect)
    }

    fn apply_update(
        &self,
        state: &mut KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        update: &Update,
        transition_name: &TransitionId,
    ) -> Result<(), TransitionRefusal> {
        match update {
            Update::Assign { field, expr } => {
                let value = self.eval_expr(state, bindings, expr, transition_name)?;
                state.fields.insert(field.clone(), value);
            }
            Update::Increment { field, amount } => {
                let current = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::U64(0));
                let value = current
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                state.fields.insert(
                    field.clone(),
                    KernelValue::U64(value.saturating_add(*amount)),
                );
            }
            Update::Decrement { field, amount } => {
                let current = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::U64(0));
                let value = current
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let next = value.checked_sub(*amount).ok_or_else(|| {
                    self.eval_error(transition_name, format!("underflow decrementing `{field}`"))
                })?;
                state.fields.insert(field.clone(), KernelValue::U64(next));
            }
            Update::MapInsert { field, key, value } => {
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let mut map = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Map(BTreeMap::new()))
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                map.insert(key, value);
                state.fields.insert(field.clone(), KernelValue::Map(map));
            }
            Update::MapRemove { field, key } => {
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                let mut map = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Map(BTreeMap::new()))
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                map.remove(&key);
                state.fields.insert(field.clone(), KernelValue::Map(map));
            }
            Update::MapIncrement { field, key, amount } => {
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                let mut map = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Map(BTreeMap::new()))
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let current = map
                    .get(&key)
                    .cloned()
                    .unwrap_or(KernelValue::U64(0))
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                map.insert(key, KernelValue::U64(current.saturating_add(*amount)));
                state.fields.insert(field.clone(), KernelValue::Map(map));
            }
            Update::MapDecrement { field, key, amount } => {
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                let mut map = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Map(BTreeMap::new()))
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let current = map
                    .get(&key)
                    .cloned()
                    .unwrap_or(KernelValue::U64(0))
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let next = current.checked_sub(*amount).ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        format!("underflow decrementing map entry in `{field}`"),
                    )
                })?;
                map.insert(key, KernelValue::U64(next));
                state.fields.insert(field.clone(), KernelValue::Map(map));
            }
            Update::SetInsert { field, value } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let mut set = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Set(BTreeSet::new()))
                    .into_set()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                set.insert(value);
                state.fields.insert(field.clone(), KernelValue::Set(set));
            }
            Update::SetRemove { field, value } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let mut set = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Set(BTreeSet::new()))
                    .into_set()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                set.remove(&value);
                state.fields.insert(field.clone(), KernelValue::Set(set));
            }
            Update::SeqAppend { field, value } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let mut seq = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Seq(Vec::new()))
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                seq.push(value);
                state.fields.insert(field.clone(), KernelValue::Seq(seq));
            }
            Update::SeqPrepend { field, values } => {
                let values = self.eval_expr(state, bindings, values, transition_name)?;
                let mut prefix = values
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let mut seq = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Seq(Vec::new()))
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                prefix.append(&mut seq);
                state.fields.insert(field.clone(), KernelValue::Seq(prefix));
            }
            Update::SeqPopFront { field } => {
                let mut seq = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Seq(Vec::new()))
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                if !seq.is_empty() {
                    seq.remove(0);
                }
                state.fields.insert(field.clone(), KernelValue::Seq(seq));
            }
            Update::SeqRemoveValue { field, value } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let mut seq = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Seq(Vec::new()))
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                if let Some(index) = seq.iter().position(|item| item == &value) {
                    seq.remove(index);
                }
                state.fields.insert(field.clone(), KernelValue::Seq(seq));
            }
            Update::SeqRemoveAll { field, values } => {
                let values = self.eval_expr(state, bindings, values, transition_name)?;
                let values = values
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let mut seq = state
                    .fields
                    .get(field)
                    .cloned()
                    .unwrap_or(KernelValue::Seq(Vec::new()))
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                for value in values {
                    if let Some(index) = seq.iter().position(|item| item == &value) {
                        seq.remove(index);
                    }
                }
                state.fields.insert(field.clone(), KernelValue::Seq(seq));
            }
            Update::Conditional {
                condition,
                then_updates,
                else_updates,
            } => {
                let condition = self.eval_expr(state, bindings, condition, transition_name)?;
                let condition = condition
                    .as_bool()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let branch = if condition {
                    then_updates
                } else {
                    else_updates
                };
                for nested in branch {
                    self.apply_update(state, bindings, nested, transition_name)?;
                }
            }
            Update::ForEach {
                binding,
                over,
                updates,
            } => {
                let values = self.eval_expr(state, bindings, over, transition_name)?;
                let iterable = values
                    .into_iterable()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                for value in iterable {
                    let mut nested = bindings.clone();
                    nested.insert(binding.clone(), value);
                    for nested_update in updates {
                        self.apply_update(state, &nested, nested_update, transition_name)?;
                    }
                }
            }
        }
        Ok(())
    }

    // The explicit typed oracle models ToolName's symmetric PartialEq with
    // str/String. The legacy oracle keeps structural equality. Neither path
    // erases nominal collection keys or widens other named domains.
    fn expression_values_equal(&self, left: &KernelValue, right: &KernelValue) -> bool {
        match (left, right) {
            (KernelValue::Named { type_name, value }, KernelValue::String(text))
            | (KernelValue::String(text), KernelValue::Named { type_name, value })
                if self.context.typed_records.is_some()
                    && type_name.as_str() == "ToolName"
                    && matches!(
                        named_type_atom(&self.context, type_name),
                        Some(meerkat_machine_schema::RustTypeAtom::TypePath(path))
                            if path == "meerkat_core::types::ToolName"
                    ) =>
            {
                matches!(value.as_ref(), KernelValue::String(name) if name == text)
            }
            _ => left == right,
        }
    }

    fn eval_expr(
        &self,
        state: &KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        expr: &Expr,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        match expr {
            Expr::Bool(value) => Ok(KernelValue::Bool(*value)),
            Expr::U64(value) => Ok(KernelValue::U64(*value)),
            Expr::U64Max => Ok(KernelValue::U64(u64::MAX)),
            Expr::String(value) => Ok(KernelValue::String(value.clone())),
            Expr::NamedVariant { enum_name, variant } => Ok(KernelValue::NamedVariant {
                enum_name: enum_name.clone(),
                variant: variant.clone(),
            }),
            Expr::FieldAccess { base, field } => {
                let base = self.eval_expr(state, bindings, base, transition_name)?;
                type_path_field(&base, field.as_str())
                    .cloned()
                    .ok_or_else(|| {
                        self.eval_error(
                            transition_name,
                            format!("field projection `{field}` not present"),
                        )
                    })
            }
            Expr::EnumVariantIs {
                value,
                enum_name,
                variant,
            } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                Ok(KernelValue::Bool(kernel_value_enum_variant_matches(
                    &value, enum_name, variant,
                )))
            }
            Expr::EnumStringSetPayload {
                value,
                enum_name,
                variant,
                field,
            } => {
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                if !kernel_value_enum_variant_matches(&value, enum_name, variant) {
                    return Ok(KernelValue::Set(BTreeSet::new()));
                }
                match type_path_field(&value, field.as_str()) {
                    Some(KernelValue::Set(items)) => Ok(KernelValue::Set(items.clone())),
                    Some(KernelValue::Named { value, .. }) => match value.as_ref() {
                        KernelValue::Set(items) => Ok(KernelValue::Set(items.clone())),
                        _ => Ok(KernelValue::Set(BTreeSet::new())),
                    },
                    _ => Ok(KernelValue::Set(BTreeSet::new())),
                }
            }
            Expr::EmptySet => Ok(KernelValue::Set(BTreeSet::new())),
            Expr::EmptyMap => Ok(KernelValue::Map(BTreeMap::new())),
            Expr::SeqLiteral(items) => Ok(KernelValue::Seq(
                items
                    .iter()
                    .map(|item| self.eval_expr(state, bindings, item, transition_name))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            Expr::CurrentPhase => Ok(KernelValue::String(state.phase.as_str().to_owned())),
            Expr::Phase(phase) => Ok(KernelValue::String(phase.as_str().to_owned())),
            Expr::Field(field) => state.fields.get(field).cloned().ok_or_else(|| {
                self.eval_error(transition_name, format!("unknown field `{field}`"))
            }),
            Expr::Binding(binding) => bindings.get(binding).cloned().ok_or_else(|| {
                self.eval_error(transition_name, format!("unknown binding `{binding}`"))
            }),
            Expr::Variant(variant) => Ok(KernelValue::String(variant.clone())),
            Expr::None => Ok(KernelValue::None),
            Expr::IfElse {
                condition,
                then_expr,
                else_expr,
            } => {
                let condition = self.eval_expr(state, bindings, condition, transition_name)?;
                let condition = condition
                    .as_bool()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                if condition {
                    self.eval_expr(state, bindings, then_expr, transition_name)
                } else {
                    self.eval_expr(state, bindings, else_expr, transition_name)
                }
            }
            Expr::Not(inner) => {
                let value = self.eval_expr(state, bindings, inner, transition_name)?;
                Ok(KernelValue::Bool(!value.as_bool().map_err(|reason| {
                    self.eval_error(transition_name, reason)
                })?))
            }
            Expr::And(items) => {
                for item in items {
                    let value = self.eval_expr(state, bindings, item, transition_name)?;
                    if !value
                        .as_bool()
                        .map_err(|reason| self.eval_error(transition_name, reason))?
                    {
                        return Ok(KernelValue::Bool(false));
                    }
                }
                Ok(KernelValue::Bool(true))
            }
            Expr::Or(items) => {
                for item in items {
                    let value = self.eval_expr(state, bindings, item, transition_name)?;
                    if value
                        .as_bool()
                        .map_err(|reason| self.eval_error(transition_name, reason))?
                    {
                        return Ok(KernelValue::Bool(true));
                    }
                }
                Ok(KernelValue::Bool(false))
            }
            Expr::Eq(left, right) => {
                let left = self.eval_expr(state, bindings, left, transition_name)?;
                let right = self.eval_expr(state, bindings, right, transition_name)?;
                Ok(KernelValue::Bool(
                    self.expression_values_equal(&left, &right),
                ))
            }
            Expr::Neq(left, right) => {
                let left = self.eval_expr(state, bindings, left, transition_name)?;
                let right = self.eval_expr(state, bindings, right, transition_name)?;
                Ok(KernelValue::Bool(
                    !self.expression_values_equal(&left, &right),
                ))
            }
            Expr::Add(left, right) => Ok(KernelValue::U64(
                self.eval_expr(state, bindings, left, transition_name)?
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?
                    + self
                        .eval_expr(state, bindings, right, transition_name)?
                        .as_u64()
                        .map_err(|reason| self.eval_error(transition_name, reason))?,
            )),
            Expr::Sub(left, right) => {
                let left = self
                    .eval_expr(state, bindings, left, transition_name)?
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let right = self
                    .eval_expr(state, bindings, right, transition_name)?
                    .as_u64()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let value = left.checked_sub(right).ok_or_else(|| {
                    self.eval_error(transition_name, "subtraction underflow".to_string())
                })?;
                Ok(KernelValue::U64(value))
            }
            Expr::Gt(left, right) => self.compare_values(
                state,
                bindings,
                left,
                right,
                transition_name,
                |left, right| left > right,
            ),
            Expr::Gte(left, right) => self.compare_values(
                state,
                bindings,
                left,
                right,
                transition_name,
                |left, right| left >= right,
            ),
            Expr::Lt(left, right) => self.compare_values(
                state,
                bindings,
                left,
                right,
                transition_name,
                |left, right| left < right,
            ),
            Expr::Lte(left, right) => self.compare_values(
                state,
                bindings,
                left,
                right,
                transition_name,
                |left, right| left <= right,
            ),
            Expr::Contains { collection, value } => {
                let collection = self.eval_expr(state, bindings, collection, transition_name)?;
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                Ok(KernelValue::Bool(match collection {
                    KernelValue::Seq(items) => items.contains(&value),
                    KernelValue::Set(items) => items.contains(&value),
                    KernelValue::Map(items) => items.contains_key(&value),
                    KernelValue::String(items) => match value {
                        KernelValue::String(needle) => items.contains(&needle),
                        _ => false,
                    },
                    KernelValue::NamedVariant { .. }
                    | KernelValue::Named { .. }
                    | KernelValue::Bool(_)
                    | KernelValue::U64(_)
                    | KernelValue::None => false,
                }))
            }
            Expr::SeqStartsWith { seq, prefix } => {
                let seq = self.eval_expr(state, bindings, seq, transition_name)?;
                let prefix = self.eval_expr(state, bindings, prefix, transition_name)?;
                let seq = seq
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let prefix = prefix
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                Ok(KernelValue::Bool(seq.starts_with(&prefix)))
            }
            Expr::SeqElements(inner) => {
                let inner = self.eval_expr(state, bindings, inner, transition_name)?;
                let seq = inner
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                Ok(KernelValue::Set(seq.into_iter().collect()))
            }
            Expr::Len(inner) => {
                let inner = self.eval_expr(state, bindings, inner, transition_name)?;
                let len = match inner {
                    KernelValue::Seq(items) => items.len(),
                    KernelValue::Set(items) => items.len(),
                    KernelValue::Map(items) => items.len(),
                    KernelValue::String(items) => items.chars().count(),
                    KernelValue::Named { type_name, value }
                        if named_value_type_is(&type_name, TOOL_VISIBILITY_WITNESS_TYPE) =>
                    {
                        tool_visibility_witness_identity_len(&self.context, value.as_ref())
                            .ok_or_else(|| {
                                self.eval_error(
                                    transition_name,
                                    "Len expects structural ToolVisibilityWitness authority"
                                        .to_string(),
                                )
                            })?
                    }
                    KernelValue::Named { value, .. } => match *value {
                        KernelValue::Seq(items) => items.len(),
                        KernelValue::Set(items) => items.len(),
                        KernelValue::Map(items) => items.len(),
                        KernelValue::String(items) => items.chars().count(),
                        KernelValue::NamedVariant { .. }
                        | KernelValue::Named { .. }
                        | KernelValue::Bool(_)
                        | KernelValue::U64(_)
                        | KernelValue::None => {
                            return Err(self.eval_error(
                                transition_name,
                                "Len expects seq, set, map, or string".to_string(),
                            ));
                        }
                    },
                    KernelValue::NamedVariant { .. }
                    | KernelValue::Bool(_)
                    | KernelValue::U64(_)
                    | KernelValue::None => {
                        return Err(self.eval_error(
                            transition_name,
                            "Len expects seq, set, map, or string".to_string(),
                        ));
                    }
                };
                Ok(KernelValue::U64(len as u64))
            }
            Expr::Count { collection, value } => {
                let collection = self.eval_expr(state, bindings, collection, transition_name)?;
                let value = self.eval_expr(state, bindings, value, transition_name)?;
                let count = match collection {
                    KernelValue::Seq(items) => items.iter().filter(|item| *item == &value).count(),
                    KernelValue::Set(items) => usize::from(items.contains(&value)),
                    KernelValue::String(items) => match value {
                        KernelValue::String(needle) => items.matches(&needle).count(),
                        _ => 0,
                    },
                    KernelValue::Map(_)
                    | KernelValue::NamedVariant { .. }
                    | KernelValue::Named { .. }
                    | KernelValue::Bool(_)
                    | KernelValue::U64(_)
                    | KernelValue::None => {
                        return Err(self.eval_error(
                            transition_name,
                            "Count expects seq, set, or string".to_string(),
                        ));
                    }
                };
                Ok(KernelValue::U64(count as u64))
            }
            Expr::Head(inner) => {
                let inner = self.eval_expr(state, bindings, inner, transition_name)?;
                let seq = inner
                    .into_seq()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                Ok(seq.first().cloned().unwrap_or(KernelValue::None))
            }
            Expr::MapKeys(inner) => {
                let inner = self.eval_expr(state, bindings, inner, transition_name)?;
                let map = inner
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                Ok(KernelValue::Set(map.keys().cloned().collect()))
            }
            Expr::MapGet { map, key } => {
                let map = self.eval_expr(state, bindings, map, transition_name)?;
                let map = map
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                Ok(map.get(&key).cloned().unwrap_or(KernelValue::None))
            }
            Expr::MapLiteral(entries) => {
                let mut map = BTreeMap::new();
                for (key, value) in entries {
                    let key = self.eval_expr(state, bindings, key, transition_name)?;
                    let value = self.eval_expr(state, bindings, value, transition_name)?;
                    map.insert(key, value);
                }
                Ok(KernelValue::Map(map))
            }
            Expr::MapValue { map, key } => {
                let map = self.eval_expr(state, bindings, map, transition_name)?;
                let map = map
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                map.get(&key).cloned().ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        format!("strict map read of absent key {key:?}"),
                    )
                })
            }
            Expr::MapContainsKey { map, key } => {
                let map = self.eval_expr(state, bindings, map, transition_name)?;
                let map = map
                    .into_map()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;
                let key = self.eval_expr(state, bindings, key, transition_name)?;
                Ok(KernelValue::Bool(map.contains_key(&key)))
            }
            Expr::Some(inner) => Ok(option_some(self.eval_expr(
                state,
                bindings,
                inner,
                transition_name,
            )?)),
            Expr::Call { helper, args } => {
                let Some(helper_schema) = self
                    .context
                    .schema
                    .helpers
                    .iter()
                    .chain(self.context.schema.derived.iter())
                    .find(|candidate| candidate.name == *helper)
                else {
                    let evaluated_args = args
                        .iter()
                        .map(|arg| self.eval_expr(state, bindings, arg, transition_name))
                        .collect::<Result<Vec<_>, _>>()?;
                    return self.eval_native_helper(helper, evaluated_args, transition_name);
                };

                let mut nested_bindings = BTreeMap::new();
                for (param, arg) in helper_schema.params.iter().zip(args.iter()) {
                    nested_bindings.insert(
                        param.name.as_str().to_owned(),
                        self.eval_expr(state, bindings, arg, transition_name)?,
                    );
                }
                self.eval_helper(state, &nested_bindings, helper_schema, transition_name)
            }
            Expr::Quantified {
                quantifier,
                binding,
                over,
                body,
            } => {
                let over = self.eval_expr(state, bindings, over, transition_name)?;
                let iterable = over
                    .into_iterable()
                    .map_err(|reason| self.eval_error(transition_name, reason))?;

                match quantifier {
                    Quantifier::Any => {
                        for value in iterable {
                            let mut nested = bindings.clone();
                            nested.insert(binding.clone(), value);
                            if self
                                .eval_expr(state, &nested, body, transition_name)?
                                .as_bool()
                                .map_err(|reason| self.eval_error(transition_name, reason))?
                            {
                                return Ok(KernelValue::Bool(true));
                            }
                        }
                        Ok(KernelValue::Bool(false))
                    }
                    Quantifier::All => {
                        for value in iterable {
                            let mut nested = bindings.clone();
                            nested.insert(binding.clone(), value);
                            if !self
                                .eval_expr(state, &nested, body, transition_name)?
                                .as_bool()
                                .map_err(|reason| self.eval_error(transition_name, reason))?
                            {
                                return Ok(KernelValue::Bool(false));
                            }
                        }
                        Ok(KernelValue::Bool(true))
                    }
                }
            }
        }
    }

    fn eval_helper(
        &self,
        state: &KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        helper: &HelperSchema,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let value = self.eval_helper_body(state, bindings, helper, transition_name)?;
        self.validate_helper_return_value(helper, &value, transition_name)?;
        Ok(value)
    }

    fn eval_helper_body(
        &self,
        state: &KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        helper: &HelperSchema,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        self.eval_expr(state, bindings, &helper.body, transition_name)
    }

    fn eval_native_helper(
        &self,
        helper: &str,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        // Test-oracle support for native helpers whose production semantics
        // live in the generated/Rust machine owner. `KERNEL_NATIVE_HELPERS` is
        // the one list of what this oracle implements: an unlisted helper is
        // unknown, and a call with another argument count is refused here,
        // before the helper's arm runs. Every arm refuses a count it cannot
        // destructure as "<helper> expects <count> args"; the table test pins
        // each arm to the table through that wording.
        let Some(&(_, arity)) = KERNEL_NATIVE_HELPERS
            .iter()
            .find(|(name, _)| *name == helper)
        else {
            return Err(self.eval_error(transition_name, format!("unknown helper `{helper}`")));
        };
        if args.len() != arity {
            return Err(self.eval_error(
                transition_name,
                format!(
                    "native helper `{helper}` expects {arity} args, found {}",
                    args.len()
                ),
            ));
        }
        match helper {
            "meerkat_machine_session_id_matches_string" => {
                self.eval_meerkat_machine_session_id_matches_string(args, transition_name)
            }
            "meerkat_machine_live_bridge_authority_rows_without_operation" => self
                .eval_meerkat_machine_live_bridge_authority_rows_without_operation(
                    args,
                    transition_name,
                ),
            "meerkat_machine_live_bridge_authorities_without_operation" => self
                .eval_meerkat_machine_live_bridge_authorities_without_operation(
                    args,
                    transition_name,
                ),
            "meerkat_machine_run_contributor_count" => {
                self.eval_meerkat_machine_run_contributor_count(args, transition_name)
            }
            "meerkat_machine_run_contributor_limit" => {
                if !args.is_empty() {
                    return Err(self.eval_error(
                        transition_name,
                        "meerkat_machine_run_contributor_limit expects no args",
                    ));
                }
                let limit = meerkat_machine_schema::catalog::dsl::meerkat_machine::command_capabilities::RUNTIME_LOOP_BATCH_MAX_INPUTS;
                Ok(KernelValue::U64(u64::try_from(limit).unwrap_or(u64::MAX)))
            }
            "mob_machine_external_peer_identity_absent" => {
                self.eval_mob_machine_external_peer_identity_absent(args, transition_name)
            }
            "mob_machine_member_peer_endpoint_peer_id" => {
                self.eval_mob_machine_member_peer_endpoint_peer_id(args, transition_name)
            }
            "mob_machine_host_id_matches_peer_id" => {
                self.eval_mob_machine_host_id_matches_peer_id(args, transition_name)
            }
            "mob_machine_identity_has_session_binding" => {
                let [KernelValue::Map(bindings), identity] = args.as_slice() else {
                    return Err(self.eval_error(
                        transition_name,
                        "mob_machine_identity_has_session_binding expected a map and an identity",
                    ));
                };
                Ok(KernelValue::Bool(bindings.contains_key(identity)))
            }
            "mob_machine_next_respawn_generation" => {
                self.eval_mob_machine_next_respawn_generation(args, transition_name)
            }
            "mob_machine_next_minted_generation" => {
                self.eval_mob_machine_next_minted_generation(args, transition_name)
            }
            "mob_machine_u64_is_exact_successor" => {
                self.eval_mob_machine_u64_is_exact_successor(args, transition_name)
            }
            "mob_machine_optional_u64_is_exact_successor" => {
                self.eval_mob_machine_optional_u64_is_exact_successor(args, transition_name)
            }
            "mob_machine_members_to_spawn" => {
                self.eval_mob_machine_members_to_spawn(args, transition_name)
            }
            "mob_machine_members_to_retire" => {
                self.eval_mob_machine_members_to_retire(args, transition_name)
            }
            "mob_machine_fresh_rotation_sessions" => {
                self.eval_mob_machine_fresh_rotation_sessions(args, transition_name)
            }
            "mob_machine_placed_kickoff_custody_absent_for_host" => {
                self.eval_mob_machine_placed_kickoff_custody_absent_for_host(args, transition_name)
            }
            "mob_machine_placed_cleanup_absent_for_identity" => {
                self.eval_mob_machine_placed_cleanup_absent_for_identity(args, transition_name)
            }
            "mob_machine_host_binding_generation_tombstone" => {
                let [host_id, binding_generation]: [KernelValue; 2] =
                    args.try_into().map_err(|_| {
                        self.eval_error(
                            transition_name,
                            "mob_machine_host_binding_generation_tombstone expects two args",
                        )
                    })?;
                let type_name = NamedTypeId::parse("HostBindingGenerationTombstone")
                    .map_err(|error| self.eval_error(transition_name, error.to_string()))?;
                Ok(KernelValue::Named {
                    type_name,
                    value: Box::new(KernelValue::Map(BTreeMap::from([
                        (string_key("host_id"), host_id),
                        (string_key("binding_generation"), binding_generation),
                    ]))),
                })
            }
            "mob_machine_placed_cleanup_obligation" => {
                self.eval_mob_machine_placed_cleanup_obligation(args, transition_name)
            }
            "mob_machine_instruction_widest_snapshot_slots" => {
                self.eval_mob_machine_instruction_widest_snapshot_slots(args, transition_name)
            }
            "mob_machine_instruction_widest_snapshot_active_bytes" => self
                .eval_mob_machine_instruction_widest_snapshot_active_bytes(args, transition_name),
            "mob_machine_instruction_write_snapshot_slots" => {
                self.eval_mob_machine_instruction_write_snapshot_slots(args, transition_name)
            }
            "mob_machine_instruction_write_snapshot_active_bytes" => {
                self.eval_mob_machine_instruction_write_snapshot_active_bytes(args, transition_name)
            }
            "session_document_instruction_slot_after_set" => {
                self.eval_session_document_instruction_slot_after_set(args, transition_name)
            }
            "session_document_instruction_active_bytes" => {
                self.eval_session_document_instruction_active_bytes(args, transition_name)
            }
            "session_document_instruction_active_slots" => {
                self.eval_session_document_instruction_active_slots(args, transition_name)
            }
            "session_document_activation_retired_after" => {
                self.eval_session_document_activation_retired_after(args, transition_name)
            }
            _ => Err(self.eval_error(transition_name, format!("unknown helper `{helper}`"))),
        }
    }

    /// The kinds and the member targets of the records as a write leaves
    /// them: `slot` takes the write's kind and names the write's member, or
    /// no member when the write has none.
    fn instruction_targets_after_write(
        &self,
        target_kind: KernelValue,
        target_member: KernelValue,
        slot: &KernelValue,
        kind: KernelValue,
        member: KernelValue,
        transition_name: &TransitionId,
    ) -> Result<
        (
            BTreeMap<KernelValue, KernelValue>,
            BTreeMap<KernelValue, KernelValue>,
        ),
        TransitionRefusal,
    > {
        let mut kinds = target_kind
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut members = target_member
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        kinds.insert(slot.clone(), kind);
        match member {
            KernelValue::None => {
                members.remove(slot);
            }
            KernelValue::Map(mut some) => {
                let Some(member) = some.remove(&KernelValue::String("value".to_string())) else {
                    return Err(self.eval_error(
                        transition_name,
                        "expected an optional member, found a map without a value",
                    ));
                };
                members.insert(slot.clone(), member);
            }
            other => {
                return Err(self.eval_error(
                    transition_name,
                    format!("expected an optional member, found {other:?}"),
                ));
            }
        }
        Ok((kinds, members))
    }

    /// The records of the widest member snapshot once the write is applied:
    /// the widest snapshot of the maps the write leaves.
    fn eval_mob_machine_instruction_write_snapshot_slots(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [target_kind, target_member, slot, kind, member]: [KernelValue; 5] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "mob_machine_instruction_write_snapshot_slots expects five args",
                )
            })?;
        let (kinds, members) = self.instruction_targets_after_write(
            target_kind,
            target_member,
            &slot,
            kind,
            member,
            transition_name,
        )?;
        self.eval_mob_machine_instruction_widest_snapshot_slots(
            vec![KernelValue::Map(kinds), KernelValue::Map(members)],
            transition_name,
        )
    }

    /// The Active body bytes of the widest member snapshot once the write is
    /// applied, with the written slot Active at its body bytes.
    fn eval_mob_machine_instruction_write_snapshot_active_bytes(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [
            effect,
            bytes,
            target_kind,
            target_member,
            slot,
            body_bytes,
            kind,
            member,
        ]: [KernelValue; 8] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_instruction_write_snapshot_active_bytes expects eight args",
            )
        })?;
        let mut effects = effect
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut slot_bytes = bytes
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let (kinds, members) = self.instruction_targets_after_write(
            target_kind,
            target_member,
            &slot,
            kind,
            member,
            transition_name,
        )?;
        let active = KernelValue::NamedVariant {
            enum_name: EnumTypeId::parse("InstructionEffect")
                .map_err(|error| self.eval_error(transition_name, error.to_string()))?,
            variant: EnumVariantId::parse("Active")
                .map_err(|error| self.eval_error(transition_name, error.to_string()))?,
        };
        effects.insert(slot.clone(), active);
        slot_bytes.insert(slot, body_bytes);
        self.eval_mob_machine_instruction_widest_snapshot_active_bytes(
            vec![
                KernelValue::Map(effects),
                KernelValue::Map(slot_bytes),
                KernelValue::Map(kinds),
                KernelValue::Map(members),
            ],
            transition_name,
        )
    }

    /// Whether `slot` is a member-targeted record: its kind is Member or
    /// MemberAndForks and the member map names it. Answers that member and
    /// whether the record is also for the member's forks.
    fn instruction_slot_member<'a>(
        &self,
        slot: &KernelValue,
        target_kind: &BTreeMap<KernelValue, KernelValue>,
        target_member: &'a BTreeMap<KernelValue, KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<Option<(&'a KernelValue, bool)>, TransitionRefusal> {
        let (member_kind, for_forks) = match target_kind.get(slot) {
            Some(kind) => {
                let kind = kind
                    .as_named_variant("InstructionTargetKind")
                    .map_err(|error| self.eval_error(transition_name, error))?;
                (
                    kind == "Member" || kind == "MemberAndForks",
                    kind == "MemberAndForks",
                )
            }
            None => (false, false),
        };
        Ok(target_member
            .get(slot)
            .filter(|_| member_kind)
            .map(|member| (member, for_forks)))
    }

    /// The widest member snapshot the records allow: what is shared, plus
    /// the most one name holds of its own, alone or together with what the
    /// records of another name pass to that name's forks (any name may be
    /// seated as a fork of another). `tallies` holds per name what it holds
    /// of its own and how much of that is for its forks. Every pair of
    /// names is tried.
    fn widest_instruction_snapshot(
        shared: u64,
        tallies: &BTreeMap<&KernelValue, (u64, u64)>,
    ) -> u64 {
        let mut widest = 0_u64;
        for (name, (own, _)) in tallies {
            widest = widest.max(*own);
            for (root, (_, for_forks)) in tallies {
                if root != name {
                    widest = widest.max(own.saturating_add(*for_forks));
                }
            }
        }
        shared.saturating_add(widest)
    }

    /// The records of the widest member snapshot: the shared records (every
    /// slot that is not member-targeted) plus the most member-targeted
    /// records one name holds, alone or with the records another name's
    /// forks take.
    fn eval_mob_machine_instruction_widest_snapshot_slots(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [target_kind, target_member]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_instruction_widest_snapshot_slots expects two args",
            )
        })?;
        let target_kind = target_kind
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let target_member = target_member
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut shared = 0_u64;
        let mut tallies = BTreeMap::<&KernelValue, (u64, u64)>::new();
        for slot in target_kind.keys() {
            match self.instruction_slot_member(
                slot,
                &target_kind,
                &target_member,
                transition_name,
            )? {
                Some((member, for_forks)) => {
                    let tally = tallies.entry(member).or_insert((0, 0));
                    tally.0 = tally.0.saturating_add(1);
                    if for_forks {
                        tally.1 = tally.1.saturating_add(1);
                    }
                }
                None => shared = shared.saturating_add(1),
            }
        }
        Ok(KernelValue::U64(Self::widest_instruction_snapshot(
            shared, &tallies,
        )))
    }

    /// The Active body bytes of the widest member snapshot: the shared
    /// records' Active bytes plus the most any one member's own records
    /// hold; a slot `bytes` does not name counts nothing.
    fn eval_mob_machine_instruction_widest_snapshot_active_bytes(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [effect, bytes, target_kind, target_member]: [KernelValue; 4] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "mob_machine_instruction_widest_snapshot_active_bytes expects four args",
                )
            })?;
        let effect = effect
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let bytes = bytes
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let target_kind = target_kind
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let target_member = target_member
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut shared = 0_u64;
        let mut tallies = BTreeMap::<&KernelValue, (u64, u64)>::new();
        for (slot, slot_effect) in &effect {
            let active = slot_effect
                .as_named_variant("InstructionEffect")
                .map_err(|error| self.eval_error(transition_name, error))?
                == "Active";
            if !active {
                continue;
            }
            let slot_bytes = match bytes.get(slot) {
                Some(value) => value
                    .as_u64()
                    .map_err(|error| self.eval_error(transition_name, error))?,
                None => 0,
            };
            match self.instruction_slot_member(
                slot,
                &target_kind,
                &target_member,
                transition_name,
            )? {
                Some((member, for_forks)) => {
                    let tally = tallies.entry(member).or_insert((0, 0));
                    tally.0 = tally.0.saturating_add(slot_bytes);
                    if for_forks {
                        tally.1 = tally.1.saturating_add(slot_bytes);
                    }
                }
                None => shared = shared.saturating_add(slot_bytes),
            }
        }
        Ok(KernelValue::U64(Self::widest_instruction_snapshot(
            shared, &tallies,
        )))
    }

    /// One session's slot map with one slot set: `current` with `slot`
    /// mapped to `value`.
    fn eval_session_document_instruction_slot_after_set(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [current, slot, value]: [KernelValue; 3] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "session_document_instruction_slot_after_set expects three args",
            )
        })?;
        let mut current = current
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        current.insert(slot, value);
        Ok(KernelValue::Map(current))
    }

    /// The body bytes of one slot set's Active slots: the sum over `effect`'s
    /// Active slots of their `bytes` entry, a slot `bytes` does not name
    /// counting nothing.
    fn eval_session_document_instruction_active_bytes(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [effect, bytes]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "session_document_instruction_active_bytes expects two args",
            )
        })?;
        let effect = effect
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let bytes = bytes
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut total = 0_u64;
        for (slot, slot_effect) in &effect {
            let active = slot_effect
                .as_named_variant("InstructionEffect")
                .map_err(|error| self.eval_error(transition_name, error))?
                == "Active";
            if active {
                let slot_bytes = match bytes.get(slot) {
                    Some(value) => value
                        .as_u64()
                        .map_err(|error| self.eval_error(transition_name, error))?,
                    None => 0,
                };
                total = total.saturating_add(slot_bytes);
            }
        }
        Ok(KernelValue::U64(total))
    }

    /// The entries of a slot map whose slot is Active in `effect`: what an
    /// application puts in effect. A slot `effect` holds Absent, or does not
    /// name, is left out.
    fn eval_session_document_instruction_active_slots(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [effect, values]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "session_document_instruction_active_slots expects two args",
            )
        })?;
        let effect = effect
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let values = values
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut active_slots = BTreeMap::new();
        for (slot, value) in values {
            let Some(slot_effect) = effect.get(&slot) else {
                continue;
            };
            let active = slot_effect
                .as_named_variant("InstructionEffect")
                .map_err(|error| self.eval_error(transition_name, error))?
                == "Active";
            if active {
                active_slots.insert(slot, value);
            }
        }
        Ok(KernelValue::Map(active_slots))
    }

    /// Per activation key of `rows`, the rows a retirement leaves retired:
    /// every row but the newest, or the recovered `retired` count when that
    /// is more. A key `retired` does not name counts none retired.
    fn eval_session_document_activation_retired_after(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [rows, retired]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "session_document_activation_retired_after expects two args",
            )
        })?;
        let rows = rows
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let retired = retired
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let mut retired_after = BTreeMap::new();
        for (key, count) in rows {
            let count = count
                .as_u64()
                .map_err(|error| self.eval_error(transition_name, error))?;
            let already = match retired.get(&key) {
                Some(value) => value
                    .as_u64()
                    .map_err(|error| self.eval_error(transition_name, error))?,
                None => 0,
            };
            retired_after.insert(key, KernelValue::U64(already.max(count.saturating_sub(1))));
        }
        Ok(KernelValue::Map(retired_after))
    }

    fn eval_meerkat_machine_session_id_matches_string(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [current, candidate]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "meerkat_machine_session_id_matches_string expects two args",
            )
        })?;
        let KernelValue::String(candidate) = candidate else {
            return Err(self.eval_error(
                transition_name,
                "meerkat_machine_session_id_matches_string expected a String candidate",
            ));
        };
        let matches = match current {
            KernelValue::None => false,
            KernelValue::Map(values) if values.len() == 1 => {
                let value = values
                    .get(&KernelValue::String("value".to_string()))
                    .ok_or_else(|| {
                        self.eval_error(
                            transition_name,
                            "meerkat_machine_session_id_matches_string expected Option<SessionId>",
                        )
                    })?;
                named_or_bare_string_leaf(value, "SessionId").ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        "meerkat_machine_session_id_matches_string expected Option<SessionId>",
                    )
                })? == candidate.as_str()
            }
            other => {
                return Err(self.eval_error(
                    transition_name,
                    format!(
                        "meerkat_machine_session_id_matches_string expected Option<SessionId>, found {other:?}"
                    ),
                ));
            }
        };
        Ok(KernelValue::Bool(matches))
    }

    fn eval_meerkat_machine_live_bridge_authority_rows_without_operation(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [rows, operation_by_authority, operation_id]: [KernelValue; 3] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "meerkat_machine_live_bridge_authority_rows_without_operation expects three args",
                )
            })?;
        let rows = rows
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let operation_by_authority = operation_by_authority
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        Ok(KernelValue::Map(
            rows.into_iter()
                .filter(|(authority_id, _)| {
                    operation_by_authority.get(authority_id) != Some(&operation_id)
                })
                .collect(),
        ))
    }

    fn eval_meerkat_machine_run_contributor_count(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [run_associations, input_phases, run_id]: [KernelValue; 3] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "meerkat_machine_run_contributor_count expects three args",
                )
            })?;
        let run_associations = run_associations
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let input_phases = input_phases
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let bound = run_associations
            .iter()
            .filter(|(input_id, associated)| {
                **associated == run_id
                    && matches!(
                        input_phases.get(*input_id),
                        Some(KernelValue::NamedVariant { enum_name, variant })
                            if enum_name.as_str() == "InputPhase"
                                && matches!(
                                    variant.as_str(),
                                    "Staged" | "Applied" | "AppliedPendingConsumption"
                                )
                    )
            })
            .count();
        Ok(KernelValue::U64(u64::try_from(bound).unwrap_or(u64::MAX)))
    }

    fn eval_meerkat_machine_live_bridge_authorities_without_operation(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [authorities, operation_by_authority, operation_id]: [KernelValue; 3] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "meerkat_machine_live_bridge_authorities_without_operation expects three args",
                )
            })?;
        let authorities = authorities
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let operation_by_authority = operation_by_authority
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        Ok(KernelValue::Set(
            authorities
                .into_iter()
                .filter(|authority_id| {
                    operation_by_authority.get(authority_id) != Some(&operation_id)
                })
                .collect(),
        ))
    }

    fn eval_mob_machine_next_respawn_generation(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [identity_runtime_generations, agent_identity]: [KernelValue; 2] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "mob_machine_next_respawn_generation expects two args",
                )
            })?;
        let identity_runtime_generations = identity_runtime_generations
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        if named_or_bare_string_leaf(&agent_identity, "AgentIdentity").is_none() {
            return Err(self.eval_error(
                transition_name,
                "mob_machine_next_respawn_generation expected AgentIdentity",
            ));
        }
        let next_generation = match identity_runtime_generations.get(&agent_identity) {
            Some(generation) => named_or_bare_u64_leaf(generation, "Generation")
                .ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        "mob_machine_next_respawn_generation expected Generation map values",
                    )
                })?
                .checked_add(1),
            None => Some(0),
        };
        let Some(next_generation) = next_generation else {
            return Ok(KernelValue::None);
        };
        let generation_type = NamedTypeId::parse("Generation").map_err(|error| {
            self.eval_error(
                transition_name,
                format!("invalid Generation named type: {error}"),
            )
        })?;
        Ok(option_some(KernelValue::Named {
            type_name: generation_type,
            value: Box::new(KernelValue::U64(next_generation)),
        }))
    }

    fn eval_mob_machine_next_minted_generation(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [
            identity_runtime_generations,
            identity_generation_highwater,
            agent_identity,
        ]: [KernelValue; 3] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_next_minted_generation expects three args",
            )
        })?;
        let identity_runtime_generations = identity_runtime_generations
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_generation_highwater = identity_generation_highwater
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        if named_or_bare_string_leaf(&agent_identity, "AgentIdentity").is_none() {
            return Err(self.eval_error(
                transition_name,
                "mob_machine_next_minted_generation expected AgentIdentity",
            ));
        }
        let generation_in = |generations: &BTreeMap<KernelValue, KernelValue>| {
            generations
                .get(&agent_identity)
                .map(|generation| {
                    named_or_bare_u64_leaf(generation, "Generation").ok_or_else(|| {
                        self.eval_error(
                            transition_name,
                            "mob_machine_next_minted_generation expected Generation map values",
                        )
                    })
                })
                .transpose()
        };
        let retained = generation_in(&identity_runtime_generations)?;
        let highwater = generation_in(&identity_generation_highwater)?;
        let next_generation = match retained.max(highwater) {
            Some(generation) => generation.checked_add(1),
            None => Some(0),
        };
        let Some(next_generation) = next_generation else {
            return Ok(KernelValue::None);
        };
        let generation_type = NamedTypeId::parse("Generation").map_err(|error| {
            self.eval_error(
                transition_name,
                format!("invalid Generation named type: {error}"),
            )
        })?;
        Ok(option_some(KernelValue::Named {
            type_name: generation_type,
            value: Box::new(KernelValue::U64(next_generation)),
        }))
    }

    fn eval_mob_machine_u64_is_exact_successor(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [current, next]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_u64_is_exact_successor expects two args",
            )
        })?;
        let current = current
            .as_u64()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let next = next
            .as_u64()
            .map_err(|error| self.eval_error(transition_name, error))?;
        Ok(KernelValue::Bool(current.checked_add(1) == Some(next)))
    }

    fn eval_mob_machine_optional_u64_is_exact_successor(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [current, next]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_optional_u64_is_exact_successor expects two args",
            )
        })?;
        let current = current
            .as_u64()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let next = match next {
            KernelValue::None => None,
            KernelValue::Map(values) if values.len() == 1 => values
                .get(&KernelValue::String("value".to_string()))
                .ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        "mob_machine_optional_u64_is_exact_successor expected Option<u64>",
                    )
                })?
                .as_u64()
                .map(Some)
                .map_err(|error| self.eval_error(transition_name, error))?,
            other => {
                return Err(self.eval_error(
                    transition_name,
                    format!(
                        "mob_machine_optional_u64_is_exact_successor expected Option<u64>, found {other:?}"
                    ),
                ));
            }
        };
        Ok(KernelValue::Bool(current.checked_add(1) == next))
    }

    fn eval_mob_machine_members_to_spawn(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [
            identity_to_runtime,
            identity_entry_origins,
            identity_entry_tombstones,
            identity_entry_unreadable,
            desired,
        ]: [KernelValue; 5] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_members_to_spawn expects five args",
            )
        })?;
        let identity_to_runtime = identity_to_runtime
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_entry_origins = identity_entry_origins
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_entry_tombstones = identity_entry_tombstones
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_entry_unreadable = identity_entry_unreadable
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let desired = desired
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        Ok(KernelValue::Set(
            desired
                .into_iter()
                .filter(|identity| {
                    !identity_to_runtime.contains_key(identity)
                        && !identity_entry_origins.contains_key(identity)
                        && !identity_entry_tombstones.contains(identity)
                        && !identity_entry_unreadable.contains(identity)
                })
                .collect(),
        ))
    }

    fn eval_mob_machine_members_to_retire(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [
            identity_to_runtime,
            identity_entry_origins,
            identity_entry_unreadable,
            desired,
            retire_stale,
        ]: [KernelValue; 5] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_members_to_retire expects five args",
            )
        })?;
        let identity_to_runtime = identity_to_runtime
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_entry_origins = identity_entry_origins
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let identity_entry_unreadable = identity_entry_unreadable
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let desired = desired
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let retire_stale = retire_stale
            .as_bool()
            .map_err(|error| self.eval_error(transition_name, error))?;
        if !retire_stale {
            return Ok(KernelValue::Set(BTreeSet::new()));
        }
        Ok(KernelValue::Set(
            identity_to_runtime
                .into_keys()
                .filter(|identity| {
                    !desired.contains(identity)
                        && !identity_entry_origins.contains_key(identity)
                        && !identity_entry_unreadable.contains(identity)
                })
                .collect(),
        ))
    }

    /// The next sessions of the pending FreshSession rotations, which a
    /// destroy's admission abandons: the rotation sessions of every identity
    /// whose rotation target is not SameSession (a same-session rotation
    /// names its member's own session).
    fn eval_mob_machine_fresh_rotation_sessions(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [rotation_session_ids, rotation_targets]: [KernelValue; 2] =
            args.try_into().map_err(|_| {
                self.eval_error(
                    transition_name,
                    "mob_machine_fresh_rotation_sessions expects two args",
                )
            })?;
        let rotation_session_ids = rotation_session_ids
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let rotation_targets = rotation_targets
            .into_map()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let target_enum = EnumTypeId::parse("RotationTarget")
            .map_err(|error| self.eval_error(transition_name, error.to_string()))?;
        let same_session = EnumVariantId::parse("SameSession")
            .map_err(|error| self.eval_error(transition_name, error.to_string()))?;
        Ok(KernelValue::Map(
            rotation_session_ids
                .into_iter()
                .filter(|(identity, _)| {
                    !rotation_targets.get(identity).is_some_and(|target| {
                        kernel_value_enum_variant_matches(target, &target_enum, &same_session)
                    })
                })
                .collect(),
        ))
    }

    /// Revoke a host only after both kickoff custody sets release it. The
    /// production predicate compares host identities, regardless of the
    /// obligation's member or binding generation.
    fn eval_mob_machine_placed_kickoff_custody_absent_for_host(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [pending, resolved, host_id]: [KernelValue; 3] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_placed_kickoff_custody_absent_for_host expects three args",
            )
        })?;
        let pending = pending
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let resolved = resolved
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let host_id = named_or_bare_string_leaf(&host_id, "HostId").ok_or_else(|| {
            self.eval_error(
                transition_name,
                "mob_machine_placed_kickoff_custody_absent_for_host expected HostId",
            )
        })?;
        for obligation in pending.iter().chain(&resolved) {
            if let KernelValue::Named { type_name, .. } = obligation
                && type_name.as_str() != "PlacedKickoffObligation"
            {
                return Err(self.eval_error(
                    transition_name,
                    "mob_machine_placed_kickoff_custody_absent_for_host expected PlacedKickoffObligation",
                ));
            }
            let obligation_host = type_path_field(obligation, "host_id")
                .and_then(|host| named_or_bare_string_leaf(host, "HostId"))
                .ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        "mob_machine_placed_kickoff_custody_absent_for_host expected an obligation with HostId",
                    )
                })?;
            if obligation_host == host_id {
                return Ok(KernelValue::Bool(false));
            }
        }
        Ok(KernelValue::Bool(true))
    }

    fn eval_mob_machine_placed_cleanup_absent_for_identity(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [obligations, agent_identity]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_placed_cleanup_absent_for_identity expects two args",
            )
        })?;
        let obligations = obligations
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let agent_identity = named_or_bare_string_leaf(&agent_identity, "AgentIdentity")
            .ok_or_else(|| {
                self.eval_error(
                    transition_name,
                    "mob_machine_placed_cleanup_absent_for_identity expected AgentIdentity",
                )
            })?;
        for obligation in &obligations {
            let obligation_identity = placed_cleanup_obligation_agent_identity(obligation)
                .ok_or_else(|| {
                    self.eval_error(
                        transition_name,
                        "mob_machine_placed_cleanup_absent_for_identity expected obligations with AgentIdentity",
                    )
                })?;
            if obligation_identity == agent_identity {
                return Ok(KernelValue::Bool(false));
            }
        }
        Ok(KernelValue::Bool(true))
    }

    fn eval_mob_machine_placed_cleanup_obligation(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [
            agent_identity,
            spawn_id,
            generation,
            fence_token,
            provision_operation_id,
            operation_owner_session_id,
            expected_phase,
        ]: [KernelValue; 7] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_placed_cleanup_obligation expects seven args",
            )
        })?;
        let obligation_type =
            NamedTypeId::parse("PlacedCarrierCleanupObligation").map_err(|error| {
                self.eval_error(
                    transition_name,
                    format!("invalid PlacedCarrierCleanupObligation named type: {error}"),
                )
            })?;
        Ok(KernelValue::Named {
            type_name: obligation_type,
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (string_key("agent_identity"), agent_identity),
                (string_key("spawn_id"), spawn_id),
                (string_key("generation"), generation),
                (string_key("fence_token"), fence_token),
                (string_key("provision_operation_id"), provision_operation_id),
                (
                    string_key("operation_owner_session_id"),
                    operation_owner_session_id,
                ),
                (string_key("expected_phase"), expected_phase),
            ]))),
        })
    }

    /// Project the peer identity held by the complete member endpoint. This
    /// preserves the field's representation, just as production clones it.
    fn eval_mob_machine_member_peer_endpoint_peer_id(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [endpoint]: [KernelValue; 1] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_member_peer_endpoint_peer_id expects one arg",
            )
        })?;
        let endpoint_type = NamedTypeId::parse("MemberPeerEndpoint")
            .map_err(|error| self.eval_error(transition_name, error.to_string()))?;
        if !self.value_matches_type(&endpoint, &TypeRef::Named(endpoint_type)) {
            return Err(self.eval_error(
                transition_name,
                "mob_machine_member_peer_endpoint_peer_id expected MemberPeerEndpoint",
            ));
        }
        type_path_field(&endpoint, "peer_id")
            .cloned()
            .ok_or_else(|| {
                self.eval_error(
                    transition_name,
                    "mob_machine_member_peer_endpoint_peer_id expected a peer_id field",
                )
            })
    }

    /// Host and peer ids are distinct nominal types, but this production
    /// predicate compares their underlying text to prevent routing collisions.
    fn eval_mob_machine_host_id_matches_peer_id(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [host_id, peer_id]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_host_id_matches_peer_id expects two args",
            )
        })?;
        for (value, type_name) in [(&host_id, "HostId"), (&peer_id, "PeerId")] {
            let named_type = NamedTypeId::parse(type_name)
                .map_err(|error| self.eval_error(transition_name, error.to_string()))?;
            if !self.value_matches_type(value, &TypeRef::Named(named_type)) {
                return Err(self.eval_error(
                    transition_name,
                    format!("mob_machine_host_id_matches_peer_id expected {type_name}"),
                ));
            }
        }
        let host_id = named_or_bare_string_leaf(&host_id, "HostId").ok_or_else(|| {
            self.eval_error(
                transition_name,
                "mob_machine_host_id_matches_peer_id expected HostId text",
            )
        })?;
        let peer_id = named_or_bare_string_leaf(&peer_id, "PeerId").ok_or_else(|| {
            self.eval_error(
                transition_name,
                "mob_machine_host_id_matches_peer_id expected PeerId text",
            )
        })?;
        Ok(KernelValue::Bool(host_id == peer_id))
    }

    fn eval_mob_machine_external_peer_identity_absent(
        &self,
        args: Vec<KernelValue>,
        transition_name: &TransitionId,
    ) -> Result<KernelValue, TransitionRefusal> {
        let [edges, agent_identity]: [KernelValue; 2] = args.try_into().map_err(|_| {
            self.eval_error(
                transition_name,
                "mob_machine_external_peer_identity_absent expects two args",
            )
        })?;
        let edges = edges
            .into_set()
            .map_err(|error| self.eval_error(transition_name, error))?;
        let agent_identity =
            named_string_leaf(&agent_identity, "AgentIdentity").ok_or_else(|| {
                self.eval_error(
                    transition_name,
                    "mob_machine_external_peer_identity_absent expected AgentIdentity",
                )
            })?;
        let absent = edges.iter().all(|edge| {
            external_peer_edge_endpoint_name(edge).is_none_or(|name| name != agent_identity)
        });
        Ok(KernelValue::Bool(absent))
    }

    fn validate_helper_return_value(
        &self,
        helper: &HelperSchema,
        value: &KernelValue,
        transition_name: &TransitionId,
    ) -> Result<(), TransitionRefusal> {
        if self.type_contains_constrained_string_enum(&helper.returns)
            && !self.value_matches_type(value, &helper.returns)
        {
            return Err(self.eval_error(
                transition_name,
                format!(
                    "helper `{}` return value does not match declared type",
                    helper.name
                ),
            ));
        }
        Ok(())
    }

    fn compare_values(
        &self,
        state: &KernelState,
        bindings: &BTreeMap<String, KernelValue>,
        left: &Expr,
        right: &Expr,
        transition_name: &TransitionId,
        predicate: impl FnOnce(&KernelValue, &KernelValue) -> bool,
    ) -> Result<KernelValue, TransitionRefusal> {
        let left = self.eval_expr(state, bindings, left, transition_name)?;
        let right = self.eval_expr(state, bindings, right, transition_name)?;
        Ok(KernelValue::Bool(predicate(&left, &right)))
    }

    fn eval_error(
        &self,
        transition_name: &TransitionId,
        reason: impl Into<String>,
    ) -> TransitionRefusal {
        TransitionRefusal::EvaluationError {
            machine: self.context.schema.machine.clone(),
            transition: transition_name.clone(),
            reason: reason.into(),
        }
    }

    fn default_value_for_type(&self, ty: &TypeRef) -> KernelValue {
        default_value_for_type(&self.context, ty)
    }

    fn value_matches_type(&self, value: &KernelValue, ty: &TypeRef) -> bool {
        value_matches_type(&self.context, value, ty)
    }

    fn validate_state_fields(
        &self,
        state: &KernelState,
        transition_name: &TransitionId,
    ) -> Result<(), TransitionRefusal> {
        for field in &self.context.schema.state.fields {
            if !self.type_contains_constrained_string_enum(&field.ty) {
                continue;
            }
            let Some(value) = state.fields.get(&field.name) else {
                return Err(self.eval_error(
                    transition_name,
                    format!("missing state field `{}`", field.name),
                ));
            };
            if !self.value_matches_type(value, &field.ty) {
                return Err(self.eval_error(
                    transition_name,
                    format!("state field `{}` does not match declared type", field.name),
                ));
            }
        }
        Ok(())
    }

    fn validate_effect_fields(
        &self,
        effect: &KernelEffect,
        transition_name: &TransitionId,
    ) -> Result<(), TransitionRefusal> {
        let variant = self
            .context
            .schema
            .effects
            .variant_named(effect.variant.as_str())
            .map_err(|_| {
                self.eval_error(
                    transition_name,
                    format!("unknown effect variant `{}`", effect.variant),
                )
            })?;
        for field in &variant.fields {
            if !self.type_contains_constrained_string_enum(&field.ty) {
                continue;
            }
            let Some(value) = effect.fields.get(&field.name) else {
                return Err(self.eval_error(
                    transition_name,
                    format!(
                        "effect `{}` field `{}` is missing",
                        effect.variant, field.name
                    ),
                ));
            };
            if !self.value_matches_type(value, &field.ty) {
                return Err(self.eval_error(
                    transition_name,
                    format!(
                        "effect `{}` field `{}` does not match declared type",
                        effect.variant, field.name
                    ),
                ));
            }
        }
        Ok(())
    }

    fn type_contains_constrained_string_enum(&self, ty: &TypeRef) -> bool {
        match ty {
            TypeRef::Named(name) => matches!(
                named_type_atom(&self.context, name),
                Some(
                    meerkat_machine_schema::RustTypeAtom::StringEnum { .. }
                        | meerkat_machine_schema::RustTypeAtom::TypePathEnum { .. }
                        | meerkat_machine_schema::RustTypeAtom::TypePathFieldPresenceSet { .. }
                        | meerkat_machine_schema::RustTypeAtom::TypePathStruct { .. }
                ) | None
            ),
            TypeRef::Enum(_) => true,
            TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
                self.type_contains_constrained_string_enum(inner)
            }
            TypeRef::Map(key, value) => {
                self.type_contains_constrained_string_enum(key)
                    || self.type_contains_constrained_string_enum(value)
            }
            TypeRef::Bool | TypeRef::U32 | TypeRef::U64 | TypeRef::String => false,
        }
    }
}

fn named_string_leaf<'a>(value: &'a KernelValue, expected_type: &str) -> Option<&'a str> {
    match value {
        KernelValue::Named { type_name, value } if type_name.as_str() == expected_type => {
            string_leaf(value)
        }
        _ => None,
    }
}

fn named_u64_leaf(value: &KernelValue, expected_type: &str) -> Option<u64> {
    match value {
        KernelValue::Named { type_name, value } if type_name.as_str() == expected_type => {
            match value.as_ref() {
                KernelValue::U64(value) => Some(*value),
                _ => None,
            }
        }
        _ => None,
    }
}

fn named_or_bare_string_leaf<'a>(value: &'a KernelValue, expected_type: &str) -> Option<&'a str> {
    match value {
        KernelValue::String(value) => Some(value.as_str()),
        _ => named_string_leaf(value, expected_type),
    }
}

fn named_or_bare_u64_leaf(value: &KernelValue, expected_type: &str) -> Option<u64> {
    match value {
        KernelValue::U64(value) => Some(*value),
        _ => named_u64_leaf(value, expected_type),
    }
}

fn string_leaf(value: &KernelValue) -> Option<&str> {
    match value {
        KernelValue::String(value) => Some(value.as_str()),
        KernelValue::Named { value, .. } => string_leaf(value),
        _ => None,
    }
}

fn type_path_field<'a>(value: &'a KernelValue, field: &str) -> Option<&'a KernelValue> {
    let value = match value {
        KernelValue::Named { value, .. } => value.as_ref(),
        other => other,
    };
    let KernelValue::Map(fields) = value else {
        return None;
    };
    fields.get(&string_key(field))
}

fn kernel_value_enum_variant_matches(
    value: &KernelValue,
    expected_enum: &EnumTypeId,
    expected_variant: &EnumVariantId,
) -> bool {
    match value {
        KernelValue::Named { type_name, value } if type_name.as_str() == expected_enum.as_str() => {
            kernel_value_enum_variant_matches_inner(value, expected_enum, expected_variant)
        }
        other => kernel_value_enum_variant_matches_inner(other, expected_enum, expected_variant),
    }
}

fn kernel_value_enum_variant_matches_inner(
    value: &KernelValue,
    expected_enum: &EnumTypeId,
    expected_variant: &EnumVariantId,
) -> bool {
    match value {
        KernelValue::NamedVariant { enum_name, variant } => {
            enum_name == expected_enum && variant == expected_variant
        }
        KernelValue::String(tag) => tag == expected_variant.as_str(),
        KernelValue::Map(fields) => matches!(
            fields.get(&string_key("tag")),
            Some(KernelValue::String(tag)) if tag == expected_variant.as_str()
        ),
        KernelValue::Named { type_name, value } if type_name.as_str() == expected_enum.as_str() => {
            kernel_value_enum_variant_matches_inner(value, expected_enum, expected_variant)
        }
        _ => false,
    }
}

fn external_peer_edge_endpoint_name(edge: &KernelValue) -> Option<&str> {
    let endpoint = type_path_field(edge, "endpoint")?;
    let name = type_path_field(endpoint, "name")?;
    string_leaf(name)
}

fn placed_cleanup_obligation_agent_identity(obligation: &KernelValue) -> Option<&str> {
    let agent_identity = type_path_field(obligation, "agent_identity")?;
    named_or_bare_string_leaf(agent_identity, "AgentIdentity")
}

/// Synthetic transition id used in error contexts that are not raised from a
/// concrete transition (schema-init field evaluation, helper evaluation).
///
/// `<init>` and `<helper>` are not valid identity slugs, so they are threaded
/// through via a dedicated sentinel built at call sites that need one. The
/// slug `__init_helper__` is valid under [`PhaseId`]-style rules (underscores
/// and alphanumerics only) and reserved for this purpose.
fn helper_transition_id() -> TransitionId {
    #[allow(clippy::expect_used)]
    {
        TransitionId::parse("__init_helper__").expect("reserved helper sentinel slug")
    }
}

fn trigger_match_matches(on: &TriggerMatch, trigger: &RouteVariantId) -> bool {
    match (on, trigger) {
        (TriggerMatch::Input { variant, .. }, RouteVariantId::Input(other)) => variant == other,
        (TriggerMatch::Signal { variant, .. }, RouteVariantId::Signal(other)) => variant == other,
        _ => false,
    }
}

#[allow(dead_code)]
pub(crate) fn initial_state_from_schema(schema: MachineSchema) -> Result<RawState, RawRefusal> {
    GeneratedMachineKernel::new(schema).initial_state()
}

#[allow(dead_code)]
pub(crate) fn transition_from_schema(
    schema: MachineSchema,
    state: &RawState,
    input: &RawInput,
) -> Result<RawOutcome, RawRefusal> {
    GeneratedMachineKernel::new(schema).transition(state, input)
}

#[allow(dead_code)]
pub(crate) fn transition_signal_from_schema(
    schema: MachineSchema,
    state: &RawState,
    signal: &RawSignal,
) -> Result<RawOutcome, RawRefusal> {
    GeneratedMachineKernel::new(schema).transition_signal(state, signal)
}

#[allow(dead_code)]
pub(crate) fn evaluate_helper_from_schema(
    schema: MachineSchema,
    state: &RawState,
    helper_name: &str,
    args: &std::collections::BTreeMap<FieldId, RawValue>,
) -> Result<RawValue, RawRefusal> {
    GeneratedMachineKernel::new(schema).evaluate_helper(state, helper_name, args)
}

impl KernelValue {
    fn as_bool(&self) -> Result<bool, String> {
        match self {
            Self::Bool(value) => Ok(*value),
            other => Err(format!("expected bool, found {other:?}")),
        }
    }

    fn as_u64(&self) -> Result<u64, String> {
        match self {
            Self::U64(value) => Ok(*value),
            other => Err(format!("expected u64, found {other:?}")),
        }
    }

    pub fn as_string(&self) -> Result<&str, String> {
        match self {
            Self::String(value) => Ok(value.as_str()),
            other => Err(format!("expected string, found {other:?}")),
        }
    }

    pub fn as_named_variant(&self, expected_enum: &str) -> Result<&str, String> {
        match self {
            Self::NamedVariant { enum_name, variant } if enum_name.as_str() == expected_enum => {
                Ok(variant.as_str())
            }
            Self::NamedVariant { enum_name, .. } => Err(format!(
                "expected named variant of enum `{expected_enum}`, found enum `{enum_name}`"
            )),
            other => Err(format!("expected named variant, found {other:?}")),
        }
    }

    fn into_seq(self) -> Result<Vec<KernelValue>, String> {
        match self {
            Self::Seq(items) => Ok(items),
            other => Err(format!("expected seq, found {other:?}")),
        }
    }

    fn into_set(self) -> Result<BTreeSet<KernelValue>, String> {
        match self {
            Self::Set(items) => Ok(items),
            other => Err(format!("expected set, found {other:?}")),
        }
    }

    fn into_map(self) -> Result<BTreeMap<KernelValue, KernelValue>, String> {
        match self {
            Self::Map(items) => Ok(items),
            other => Err(format!("expected map, found {other:?}")),
        }
    }

    fn into_iterable(self) -> Result<Vec<KernelValue>, String> {
        match self {
            Self::Seq(items) => Ok(items),
            Self::Set(items) => Ok(items.into_iter().collect()),
            Self::Map(items) => Ok(items.into_keys().collect()),
            other => Err(format!("expected iterable, found {other:?}")),
        }
    }
}

fn default_value_for_type(schema: &impl KernelTypeContext, ty: &TypeRef) -> KernelValue {
    match ty {
        TypeRef::Bool => KernelValue::Bool(false),
        TypeRef::U32 | TypeRef::U64 => KernelValue::U64(0),
        TypeRef::String => KernelValue::String(String::new()),
        TypeRef::Named(name) => KernelValue::Named {
            type_name: name.clone(),
            value: Box::new(default_value_for_named_type(schema, name)),
        },
        TypeRef::Enum(name) => KernelValue::NamedVariant {
            enum_name: name.clone(),
            variant: default_variant_for_enum_type(schema, name).unwrap_or_else(unset_enum_variant),
        },
        TypeRef::Option(_) => KernelValue::None,
        TypeRef::Set(_) => KernelValue::Set(BTreeSet::new()),
        TypeRef::Seq(_) => KernelValue::Seq(Vec::new()),
        TypeRef::Map(_, _) => KernelValue::Map(BTreeMap::new()),
    }
}

fn value_matches_type(schema: &impl KernelTypeContext, value: &KernelValue, ty: &TypeRef) -> bool {
    if !type_has_resolved_named_bindings(schema, ty) {
        return false;
    }

    match (value, ty) {
        (KernelValue::Bool(_), TypeRef::Bool) => true,
        // dogma #172 (runtime half): U32 and U64 are distinct bounded domains,
        // not a collapsed numeric alias. A value bound to a `U32` field must fit
        // in u32 width; the kernel rejects out-of-range values fail-closed
        // rather than silently accepting any u64. (The matching distinct-domain
        // TLA emission is the codegen half, landed in the keystone-A pass.)
        (KernelValue::U64(value), TypeRef::U32) => u32::try_from(*value).is_ok(),
        (KernelValue::U64(_), TypeRef::U64) => true,
        (KernelValue::String(_), TypeRef::String) => true,
        (KernelValue::Named { type_name, value }, TypeRef::Named(name)) if type_name == name => {
            named_type_inner_matches(schema, name, value.as_ref())
        }
        (KernelValue::NamedVariant { enum_name, variant }, TypeRef::Named(name))
            if enum_name.as_str() == name.as_str() =>
        {
            named_type_variant_matches(schema, name, variant)
        }
        // Bare (unwrapped) representation of a named value domain: shells may
        // carry named values in the atom's natural shape (e.g. a `ToolName`
        // map key as a plain string) instead of the `KernelValue::Named`
        // wrapper. Accept iff the value inhabits the named domain's atom.
        (value, TypeRef::Named(name)) if named_type_inner_matches(schema, name, value) => true,
        (KernelValue::NamedVariant { enum_name, variant }, TypeRef::Enum(name))
            if enum_name == name =>
        {
            enum_variant_matches(schema, name, variant)
        }
        (KernelValue::None, TypeRef::Option(_)) => true,
        (inner, TypeRef::Option(inner_ty)) => {
            value_matches_type(schema, inner, inner_ty)
                || option_map_matches_inner(schema, inner, inner_ty)
        }
        (KernelValue::Set(values), TypeRef::Set(inner_ty)) => values
            .iter()
            .all(|value| value_matches_type(schema, value, inner_ty)),
        (KernelValue::Seq(values), TypeRef::Seq(inner_ty)) => values
            .iter()
            .all(|value| value_matches_type(schema, value, inner_ty)),
        (KernelValue::Map(values), TypeRef::Map(key_ty, value_ty)) => {
            values.iter().all(|(key, value)| {
                value_matches_type(schema, key, key_ty)
                    && value_matches_type(schema, value, value_ty)
            })
        }
        _ => false,
    }
}

fn type_has_resolved_named_bindings(schema: &impl KernelTypeContext, ty: &TypeRef) -> bool {
    let mut visiting = BTreeSet::new();
    type_has_resolved_named_bindings_inner(schema, ty, &mut visiting)
}

fn type_has_resolved_named_bindings_inner(
    schema: &impl KernelTypeContext,
    ty: &TypeRef,
    visiting: &mut BTreeSet<String>,
) -> bool {
    match ty {
        TypeRef::Named(name) => named_type_has_resolved_named_bindings(schema, name, visiting),
        TypeRef::Enum(name) => {
            let Ok(named_type_name) = NamedTypeId::parse(name.as_str()) else {
                return false;
            };
            matches!(
                named_type_atom(schema, &named_type_name),
                Some(meerkat_machine_schema::RustTypeAtom::StringEnum { .. })
            )
        }
        TypeRef::Option(inner) | TypeRef::Set(inner) | TypeRef::Seq(inner) => {
            type_has_resolved_named_bindings_inner(schema, inner, visiting)
        }
        TypeRef::Map(key, value) => {
            type_has_resolved_named_bindings_inner(schema, key, visiting)
                && type_has_resolved_named_bindings_inner(schema, value, visiting)
        }
        TypeRef::Bool | TypeRef::U32 | TypeRef::U64 | TypeRef::String => true,
    }
}

fn named_type_has_resolved_named_bindings(
    schema: &impl KernelTypeContext,
    name: &NamedTypeId,
    visiting: &mut BTreeSet<String>,
) -> bool {
    if !visiting.insert(name.as_str().to_owned()) {
        return false;
    }
    let resolved = if let Some(record) = schema.record_binding(name) {
        record
            .fields
            .iter()
            .all(|field| type_has_resolved_named_bindings_inner(schema, &field.ty, visiting))
    } else {
        match named_type_atom(schema, name) {
            Some(meerkat_machine_schema::RustTypeAtom::TypePathStruct { fields, .. }) => {
                fields.iter().all(|field| match &field.atom {
                    TypePathStructFieldAtom::String => true,
                    TypePathStructFieldAtom::Named(name)
                    | TypePathStructFieldAtom::OptionalNamed(name) => {
                        named_type_has_resolved_named_bindings(schema, name, visiting)
                    }
                })
            }
            Some(_) => true,
            None => false,
        }
    };
    visiting.remove(name.as_str());
    resolved
}

fn default_value_for_named_type(
    schema: &impl KernelTypeContext,
    name: &NamedTypeId,
) -> KernelValue {
    if let Some(record) = schema.record_binding(name) {
        return KernelValue::Map(
            record
                .fields
                .iter()
                .map(|field| {
                    (
                        string_key(field.name.as_str()),
                        default_value_for_type(schema, &field.ty),
                    )
                })
                .collect(),
        );
    }
    match named_type_atom(schema, name) {
        Some(meerkat_machine_schema::RustTypeAtom::Bool) => KernelValue::Bool(false),
        Some(
            meerkat_machine_schema::RustTypeAtom::U8
            | meerkat_machine_schema::RustTypeAtom::U16
            | meerkat_machine_schema::RustTypeAtom::U32
            | meerkat_machine_schema::RustTypeAtom::U64,
        ) => KernelValue::U64(0),
        Some(
            meerkat_machine_schema::RustTypeAtom::String
            | meerkat_machine_schema::RustTypeAtom::TypePath(_),
        ) => KernelValue::String(String::new()),
        Some(meerkat_machine_schema::RustTypeAtom::TypePathFieldPresenceSet { .. }) => {
            KernelValue::Map(BTreeMap::new())
        }
        Some(meerkat_machine_schema::RustTypeAtom::TypePathStruct { fields, .. }) => {
            KernelValue::Map(
                fields
                    .iter()
                    .map(|field| {
                        (
                            string_key(field.name.as_str()),
                            default_value_for_type_path_struct_field(schema, field),
                        )
                    })
                    .collect(),
            )
        }
        Some(meerkat_machine_schema::RustTypeAtom::TypePathEnum { unit_variants, .. }) => {
            unit_variants
                .first()
                .map(|variant| KernelValue::String(variant.as_str().to_owned()))
                .unwrap_or_else(|| KernelValue::String(String::new()))
        }
        Some(meerkat_machine_schema::RustTypeAtom::StringEnum { variants }) => variants
            .first()
            .map(|variant| KernelValue::String(variant.as_str().to_owned()))
            .unwrap_or_else(|| KernelValue::String(String::new())),
        None => KernelValue::None,
    }
}

fn default_value_for_type_path_struct_field(
    schema: &impl KernelTypeContext,
    field: &TypePathStructField,
) -> KernelValue {
    match &field.atom {
        TypePathStructFieldAtom::String => KernelValue::String(String::new()),
        TypePathStructFieldAtom::OptionalNamed(_) => KernelValue::None,
        TypePathStructFieldAtom::Named(name) => KernelValue::Named {
            type_name: name.clone(),
            value: Box::new(default_value_for_named_type(schema, name)),
        },
    }
}

fn default_variant_for_enum_type(
    schema: &impl KernelTypeContext,
    name: &EnumTypeId,
) -> Option<EnumVariantId> {
    let named_type_name = NamedTypeId::parse(name.as_str()).ok()?;
    match named_type_atom(schema, &named_type_name) {
        Some(meerkat_machine_schema::RustTypeAtom::StringEnum { variants }) => {
            variants.first().cloned()
        }
        _ => None,
    }
}

fn unset_enum_variant() -> EnumVariantId {
    #[allow(clippy::expect_used)]
    EnumVariantId::parse("_Unset").expect("reserved default enum variant")
}

fn named_type_inner_matches(
    schema: &impl KernelTypeContext,
    name: &NamedTypeId,
    value: &KernelValue,
) -> bool {
    if let Some(record) = schema.record_binding(name) {
        let KernelValue::Map(fields) = value else {
            return false;
        };
        return fields.len() == record.fields.len()
            && record.fields.iter().all(|field| {
                fields
                    .get(&string_key(field.name.as_str()))
                    .is_some_and(|value| value_matches_type(schema, value, &field.ty))
            });
    }
    match named_type_atom(schema, name) {
        Some(meerkat_machine_schema::RustTypeAtom::Bool) => matches!(value, KernelValue::Bool(_)),
        // dogma #172 (runtime half, named-atom leg): U8/U16/U32/U64 named-type
        // atoms are distinct bounded domains, not a collapsed numeric alias. A
        // value bound to a narrower atom must fit that atom's width; the kernel
        // rejects out-of-range values fail-closed rather than silently widening.
        Some(meerkat_machine_schema::RustTypeAtom::U8) => {
            matches!(value, KernelValue::U64(value) if u8::try_from(*value).is_ok())
        }
        Some(meerkat_machine_schema::RustTypeAtom::U16) => {
            matches!(value, KernelValue::U64(value) if u16::try_from(*value).is_ok())
        }
        Some(meerkat_machine_schema::RustTypeAtom::U32) => {
            matches!(value, KernelValue::U64(value) if u32::try_from(*value).is_ok())
        }
        Some(meerkat_machine_schema::RustTypeAtom::U64) => matches!(value, KernelValue::U64(_)),
        Some(
            meerkat_machine_schema::RustTypeAtom::String
            | meerkat_machine_schema::RustTypeAtom::TypePath(_),
        ) => matches!(value, KernelValue::String(_)),
        Some(meerkat_machine_schema::RustTypeAtom::TypePathFieldPresenceSet { fields, .. }) => {
            type_path_field_presence_set_matches(schema, name, fields, value)
        }
        Some(meerkat_machine_schema::RustTypeAtom::TypePathStruct { fields, .. }) => {
            type_path_struct_matches(schema, fields, value)
        }
        Some(meerkat_machine_schema::RustTypeAtom::TypePathEnum {
            unit_variants,
            structural_variants,
            ..
        }) => {
            type_path_enum_unit_matches(name, unit_variants, value)
                || type_path_enum_structural_matches(schema, structural_variants, value)
        }
        Some(meerkat_machine_schema::RustTypeAtom::StringEnum { variants }) => {
            matches!(value, KernelValue::String(value) if variants.iter().any(|variant| variant.as_str() == value))
        }
        None => false,
    }
}

fn type_path_struct_matches(
    schema: &impl KernelTypeContext,
    expected_fields: &[TypePathStructField],
    value: &KernelValue,
) -> bool {
    let KernelValue::Map(fields) = value else {
        return false;
    };
    if fields.len() != expected_fields.len() {
        return false;
    }

    expected_fields.iter().all(|field| {
        let Some(value) = fields.get(&string_key(field.name.as_str())) else {
            return false;
        };
        match &field.atom {
            TypePathStructFieldAtom::String => matches!(value, KernelValue::String(_)),
            TypePathStructFieldAtom::Named(name) => {
                value_matches_type(schema, value, &TypeRef::Named(name.clone()))
            }
            TypePathStructFieldAtom::OptionalNamed(name) => value_matches_type(
                schema,
                value,
                &TypeRef::Option(Box::new(TypeRef::Named(name.clone()))),
            ),
        }
    })
}

fn type_path_enum_structural_matches(
    schema: &impl KernelTypeContext,
    structural_variants: &[TypePathEnumStructuralVariant],
    value: &KernelValue,
) -> bool {
    let KernelValue::Map(fields) = value else {
        return false;
    };
    let Some(KernelValue::String(tag)) = fields.get(&string_key("tag")) else {
        return false;
    };
    let Some(variant) = structural_variants
        .iter()
        .find(|variant| variant.variant.as_str() == tag)
    else {
        return false;
    };
    if fields.len() != variant.fields.len() + 1 {
        return false;
    }

    variant.fields.iter().all(|field| {
        let Some(value) = fields.get(&string_key(field.name.as_str())) else {
            return false;
        };
        match &field.atom {
            TypePathEnumPayloadAtom::StringSet => matches!(
                value,
                KernelValue::Set(values)
                    if values
                        .iter()
                        .all(|value| matches!(value, KernelValue::String(_)))
            ),
            TypePathEnumPayloadAtom::NamedSet(type_name) => matches!(
                value,
                KernelValue::Set(values)
                    if values
                        .iter()
                        .all(|value| named_domain_value_matches(schema, type_name, value))
            ),
            TypePathEnumPayloadAtom::String => matches!(value, KernelValue::String(_)),
            TypePathEnumPayloadAtom::OptionalString => {
                value_matches_type(schema, value, &TypeRef::Option(Box::new(TypeRef::String)))
            }
            TypePathEnumPayloadAtom::Named(type_name) => {
                named_domain_value_matches(schema, type_name, value)
            }
        }
    })
}

/// Whether `value` inhabits the named value domain `type_name`, accepting both
/// the `KernelValue::Named`-wrapped representation and the atom's natural bare
/// shape (mirroring [`named_type_inner_matches`] leniency for string-shaped
/// atoms used by shell constructors).
fn named_domain_value_matches(
    schema: &impl KernelTypeContext,
    type_name: &NamedTypeId,
    value: &KernelValue,
) -> bool {
    value_matches_type(schema, value, &TypeRef::Named(type_name.clone()))
        || named_type_inner_matches(schema, type_name, value)
}

fn type_path_enum_unit_matches(
    name: &NamedTypeId,
    unit_variants: &[EnumVariantId],
    value: &KernelValue,
) -> bool {
    match value {
        KernelValue::String(value) => unit_variants
            .iter()
            .any(|variant| variant.as_str() == value.as_str()),
        KernelValue::NamedVariant { enum_name, variant } if enum_name.as_str() == name.as_str() => {
            unit_variants.iter().any(|allowed| allowed == variant)
        }
        _ => false,
    }
}

fn named_type_variant_matches(
    schema: &impl KernelTypeContext,
    name: &NamedTypeId,
    variant: &EnumVariantId,
) -> bool {
    match named_type_atom(schema, name) {
        Some(meerkat_machine_schema::RustTypeAtom::StringEnum { variants }) => {
            variants.iter().any(|allowed| allowed == variant)
        }
        Some(meerkat_machine_schema::RustTypeAtom::TypePathEnum { unit_variants, .. }) => {
            unit_variants.iter().any(|allowed| allowed == variant)
        }
        _ => false,
    }
}

fn named_type_atom<'a>(
    schema: &'a impl KernelTypeContext,
    name: &NamedTypeId,
) -> Option<&'a meerkat_machine_schema::RustTypeAtom> {
    schema
        .legacy_schema()
        .named_type_binding(name)
        .map(|binding| &binding.rust)
}

fn enum_variant_matches(
    schema: &impl KernelTypeContext,
    name: &EnumTypeId,
    variant: &EnumVariantId,
) -> bool {
    let Ok(named_type_name) = NamedTypeId::parse(name.as_str()) else {
        return false;
    };
    match named_type_atom(schema, &named_type_name) {
        Some(meerkat_machine_schema::RustTypeAtom::StringEnum { variants }) => {
            variants.iter().any(|allowed| allowed == variant)
        }
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::redundant_clone)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use meerkat_machine_schema::catalog::dsl::{
        dsl_meerkat_machine as meerkat_machine, dsl_mob_machine as mob_machine,
        dsl_typed_meerkat_machine as typed_meerkat_machine,
    };
    use meerkat_machine_schema::identity::{
        EffectVariantId, EnumTypeId, EnumVariantId, FieldId, InputVariantId, NamedTypeId, PhaseId,
        SignalVariantId, TransitionId,
    };
    use meerkat_machine_schema::{TypeRef, canonical_machine_schemas};

    use super::{
        GeneratedMachineKernel, KERNEL_NATIVE_HELPERS, KERNEL_UNIMPLEMENTED_NATIVE_HELPERS,
        KernelInput, KernelSignal, KernelValue, TransitionRefusal, default_value_for_type,
        option_some, string_key, value_matches_type,
    };

    fn input_id(slug: &str) -> InputVariantId {
        #[allow(clippy::expect_used)]
        InputVariantId::parse(slug).expect("valid input variant slug")
    }

    fn signal_id(slug: &str) -> SignalVariantId {
        #[allow(clippy::expect_used)]
        SignalVariantId::parse(slug).expect("valid signal variant slug")
    }

    fn field_id(slug: &str) -> FieldId {
        #[allow(clippy::expect_used)]
        FieldId::parse(slug).expect("valid field slug")
    }

    fn named_type_id(slug: &str) -> NamedTypeId {
        #[allow(clippy::expect_used)]
        NamedTypeId::parse(slug).expect("valid named type slug")
    }

    fn named_string(type_name: &str, value: &str) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id(type_name),
            value: Box::new(KernelValue::String(value.to_owned())),
        }
    }

    fn named_u64(type_name: &str, value: u64) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id(type_name),
            value: Box::new(KernelValue::U64(value)),
        }
    }

    fn phase_id(slug: &str) -> PhaseId {
        #[allow(clippy::expect_used)]
        PhaseId::parse(slug).expect("valid phase slug")
    }

    fn effect_id(slug: &str) -> EffectVariantId {
        #[allow(clippy::expect_used)]
        EffectVariantId::parse(slug).expect("valid effect slug")
    }

    fn transition_id(slug: &str) -> TransitionId {
        #[allow(clippy::expect_used)]
        TransitionId::parse(slug).expect("valid transition slug")
    }

    fn enum_type_id(slug: &str) -> EnumTypeId {
        #[allow(clippy::expect_used)]
        EnumTypeId::parse(slug).expect("valid enum type slug")
    }

    fn enum_variant_id(slug: &str) -> EnumVariantId {
        #[allow(clippy::expect_used)]
        EnumVariantId::parse(slug).expect("valid enum variant slug")
    }

    fn tool_filter_all() -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("ToolFilter"),
            value: Box::new(KernelValue::String("All".to_string())),
        }
    }

    fn tool_filter_allow(names: &[&str]) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("ToolFilter"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("tag".to_string()),
                    KernelValue::String("Allow".to_string()),
                ),
                (
                    KernelValue::String("names".to_string()),
                    KernelValue::Set(
                        names
                            .iter()
                            .map(|name| KernelValue::String((*name).to_string()))
                            .collect(),
                    ),
                ),
            ]))),
        }
    }

    fn tool_filter_deny(names: &[&str]) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("ToolFilter"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("tag".to_string()),
                    KernelValue::String("Deny".to_string()),
                ),
                (
                    KernelValue::String("names".to_string()),
                    KernelValue::Set(
                        names
                            .iter()
                            .map(|name| KernelValue::String((*name).to_string()))
                            .collect(),
                    ),
                ),
            ]))),
        }
    }

    fn capability_surface(image_tool_results: bool) -> KernelValue {
        let mut fields: BTreeMap<_, _> = [
            "supports_temperature",
            "supports_thinking",
            "supports_reasoning",
            "inline_video",
            "vision",
            "image_input",
            "image_tool_results",
            "supports_web_search",
            "image_generation",
            "realtime",
        ]
        .into_iter()
        .map(|name| (string_key(name), KernelValue::Bool(false)))
        .collect();
        fields.insert(
            string_key("image_tool_results"),
            KernelValue::Bool(image_tool_results),
        );
        fields.insert(string_key("call_timeout_secs"), KernelValue::None);
        KernelValue::Named {
            type_name: named_type_id("SessionLlmCapabilitySurface"),
            value: Box::new(KernelValue::Map(fields)),
        }
    }

    fn llm_identity() -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("SessionLlmIdentity"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (string_key("model"), KernelValue::String("gpt-test".into())),
                (string_key("provider"), named_string("Provider", "OpenAI")),
                (string_key("self_hosted_server_id"), KernelValue::None),
                (string_key("provider_params_repr"), KernelValue::None),
                (string_key("auth_binding"), KernelValue::None),
            ]))),
        }
    }

    #[test]
    fn session_llm_structural_values_reject_old_partial_shapes() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let schema = &kernel.context;
        let valid = [
            ("SessionLlmCapabilitySurface", capability_surface(true)),
            ("SessionLlmIdentity", llm_identity()),
            (
                "SessionToolVisibilityState",
                visibility_state(tool_filter_all(), 1, 1),
            ),
            (
                "SessionToolVisibilityDelta",
                visibility_delta(tool_filter_all(), tool_filter_all(), false, false),
            ),
        ];
        for (name, value) in valid {
            assert!(
                value_matches_type(schema, &value, &TypeRef::Named(named_type_id(name))),
                "{name}"
            );
        }
        let partial = KernelValue::Named {
            type_name: named_type_id("SessionLlmCapabilitySurface"),
            value: Box::new(KernelValue::Map(BTreeMap::from([(
                string_key("image_tool_results"),
                KernelValue::Bool(true),
            )]))),
        };
        assert!(!value_matches_type(
            schema,
            &partial,
            &TypeRef::Named(named_type_id("SessionLlmCapabilitySurface"))
        ));
        assert!(!value_matches_type(
            schema,
            &named_string("SessionLlmIdentity", "openai:gpt-test"),
            &TypeRef::Named(named_type_id("SessionLlmIdentity"))
        ));
        for (name, mut bad, field) in [
            (
                "SessionLlmCapabilitySurface",
                capability_surface(true),
                "image_tool_results",
            ),
            (
                "SessionToolVisibilityState",
                visibility_state(tool_filter_all(), 1, 1),
                "active_revision",
            ),
        ] {
            let KernelValue::Named { value, .. } = &mut bad else {
                panic!("named fixture");
            };
            let KernelValue::Map(fields) = value.as_mut() else {
                panic!("record fixture");
            };
            fields.insert(string_key(field), KernelValue::String("invalid".into()));
            assert!(!value_matches_type(
                schema,
                &bad,
                &TypeRef::Named(named_type_id(name))
            ));
        }
    }

    #[test]
    fn typed_record_matching_and_helper_arguments_reject_extra_fields() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let state = kernel.initial_state().expect("typed oracle state");
        let ty = TypeRef::Named(named_type_id("SessionLlmCapabilitySurface"));
        let capability = capability_surface(true);
        let args = |surface| {
            BTreeMap::from([
                (field_id("target_capability_surface"), surface),
                (field_id("next_capability_base_filter"), tool_filter_all()),
            ])
        };
        assert!(kernel.value_matches_type(&capability, &ty));
        assert_eq!(
            kernel
                .evaluate_helper(
                    &state,
                    "meerkat_session_llm_capability_base_filter_matches",
                    &args(capability.clone()),
                )
                .expect("complete capability record"),
            KernelValue::Bool(true),
        );

        let mut extra = capability;
        let KernelValue::Named { value, .. } = &mut extra else {
            panic!("named capability fixture");
        };
        let KernelValue::Map(fields) = value.as_mut() else {
            panic!("capability record fixture");
        };
        // This runtime-only field is absent from the typed capability record.
        assert_eq!(
            fields.insert(
                string_key("supports_mid_conversation_system_messages"),
                KernelValue::Bool(true),
            ),
            None,
        );
        assert!(!kernel.value_matches_type(&extra, &ty));
        assert!(matches!(
            kernel.evaluate_helper(
                &state,
                "meerkat_session_llm_capability_base_filter_matches",
                &args(extra),
            ),
            Err(TransitionRefusal::EvaluationError { .. })
        ));
    }

    #[test]
    fn typed_record_defaults_and_matching_retain_recursive_field_domains() {
        use meerkat_machine_schema::{
            NamedTypeBinding, TypedMachineSchema, TypedRecordBinding, TypedRecordField,
        };

        let mut schema = meerkat_machine();
        schema.named_types.extend([
            NamedTypeBinding::string("OracleLeafRecord"),
            NamedTypeBinding::string("OracleNestedRecord"),
        ]);
        let leaf_ty = TypeRef::Named(named_type_id("OracleLeafRecord"));
        let nested_ty = TypeRef::Named(named_type_id("OracleNestedRecord"));
        let mut records = typed_meerkat_machine().record_metadata().clone();
        records.insert(
            named_type_id("OracleLeafRecord"),
            TypedRecordBinding::new(
                "oracle_fixture::Leaf",
                vec![
                    TypedRecordField::new("enabled", TypeRef::Bool),
                    TypedRecordField::new("width", TypeRef::U32),
                    TypedRecordField::new("name", TypeRef::String),
                    TypedRecordField::new("session", TypeRef::Named(named_type_id("SessionId"))),
                    TypedRecordField::new("status", TypeRef::Enum(enum_type_id("OperationStatus"))),
                ],
            ),
        );
        records.insert(
            named_type_id("OracleNestedRecord"),
            TypedRecordBinding::new(
                "oracle_fixture::Nested",
                vec![
                    TypedRecordField::new("count", TypeRef::U64),
                    TypedRecordField::new("items", TypeRef::Seq(Box::new(leaf_ty.clone()))),
                    TypedRecordField::new("optional", TypeRef::Option(Box::new(leaf_ty.clone()))),
                    TypedRecordField::new("labels", TypeRef::Set(Box::new(TypeRef::String))),
                    TypedRecordField::new(
                        "index",
                        TypeRef::Map(
                            Box::new(TypeRef::String),
                            Box::new(TypeRef::Option(Box::new(leaf_ty.clone()))),
                        ),
                    ),
                ],
            ),
        );
        let kernel = GeneratedMachineKernel::new_typed(
            TypedMachineSchema::try_new(schema, records)
                .expect("recursive record fixture is valid"),
        );
        let leaf = kernel.default_value(&leaf_ty);
        assert!(kernel.value_matches_type(&leaf, &leaf_ty));
        let nested = kernel.default_value(&nested_ty);
        assert!(kernel.value_matches_type(&nested, &nested_ty));
        let KernelValue::Named { value, .. } = &leaf else {
            panic!("named leaf")
        };
        let KernelValue::Map(fields) = value.as_ref() else {
            panic!("leaf fields")
        };
        assert_eq!(fields.len(), 5);
        assert_eq!(
            fields.get(&string_key("enabled")),
            Some(&KernelValue::Bool(false))
        );
        assert_eq!(fields.get(&string_key("width")), Some(&KernelValue::U64(0)));
        assert_eq!(
            fields.get(&string_key("name")),
            Some(&KernelValue::String(String::new()))
        );
        assert!(matches!(
            fields.get(&string_key("session")),
            Some(KernelValue::Named { .. })
        ));
        assert!(matches!(
            fields.get(&string_key("status")),
            Some(KernelValue::NamedVariant { .. })
        ));
        let populated = KernelValue::Named {
            type_name: named_type_id("OracleNestedRecord"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (string_key("count"), KernelValue::U64(u64::MAX)),
                (string_key("items"), KernelValue::Seq(vec![leaf.clone()])),
                (string_key("optional"), super::option_some(leaf.clone())),
                (
                    string_key("labels"),
                    KernelValue::Set(BTreeSet::from([string_key("label")])),
                ),
                (
                    string_key("index"),
                    KernelValue::Map(BTreeMap::from([(
                        string_key("entry"),
                        super::option_some(leaf.clone()),
                    )])),
                ),
            ]))),
        };
        assert!(kernel.value_matches_type(&populated, &nested_ty));
        let mut too_wide = leaf;
        let KernelValue::Named { value, .. } = &mut too_wide else {
            panic!("named leaf")
        };
        let KernelValue::Map(fields) = value.as_mut() else {
            panic!("leaf fields")
        };
        fields.insert(
            string_key("width"),
            KernelValue::U64(u64::from(u32::MAX) + 1),
        );
        let mut bad = populated;
        let KernelValue::Named { value, .. } = &mut bad else {
            panic!("named nested")
        };
        let KernelValue::Map(fields) = value.as_mut() else {
            panic!("nested fields")
        };
        fields.insert(
            string_key("index"),
            KernelValue::Map(BTreeMap::from([(
                string_key("entry"),
                super::option_some(too_wide),
            )])),
        );
        assert!(
            !kernel.value_matches_type(&bad, &nested_ty),
            "nested U32 width must not be erased"
        );
        assert!(
            !kernel.value_matches_type(&named_string("OracleNestedRecord", "opaque"), &nested_ty),
            "typed records must not fall through to legacy strings"
        );
    }

    // This is a canonical-factory qualification, not a validity requirement for
    // generic TypedMachineSchema values. Expectations are independent of the
    // factory metadata so removing an overlay cannot erase the expected shape.
    fn qualify_canonical_session_record_defaults(
        schema: &meerkat_machine_schema::TypedMachineSchema,
    ) -> Result<(), String> {
        use meerkat_machine_schema::TypedRecordField;

        let named = |name| TypeRef::Named(named_type_id(name));
        let expected = [
            (
                "SessionLlmIdentity",
                vec![
                    ("model", TypeRef::String),
                    ("provider", named("Provider")),
                    (
                        "self_hosted_server_id",
                        TypeRef::Option(Box::new(TypeRef::String)),
                    ),
                    (
                        "provider_params_repr",
                        TypeRef::Option(Box::new(TypeRef::String)),
                    ),
                    (
                        "auth_binding",
                        TypeRef::Option(Box::new(named("AuthBindingRef"))),
                    ),
                ],
            ),
            (
                "SessionLlmCapabilitySurface",
                vec![
                    ("supports_temperature", TypeRef::Bool),
                    ("supports_thinking", TypeRef::Bool),
                    ("supports_reasoning", TypeRef::Bool),
                    ("inline_video", TypeRef::Bool),
                    ("vision", TypeRef::Bool),
                    ("image_input", TypeRef::Bool),
                    ("image_tool_results", TypeRef::Bool),
                    ("supports_web_search", TypeRef::Bool),
                    ("image_generation", TypeRef::Bool),
                    ("realtime", TypeRef::Bool),
                    ("call_timeout_secs", TypeRef::Option(Box::new(TypeRef::U64))),
                ],
            ),
            (
                "SessionToolVisibilityState",
                vec![
                    ("capability_base_filter", named("ToolFilter")),
                    ("inherited_base_filter", named("ToolFilter")),
                    ("policy_base_filter", named("ToolFilter")),
                    ("active_filter", named("ToolFilter")),
                    ("staged_filter", named("ToolFilter")),
                    (
                        "active_requested_deferred_names",
                        TypeRef::Set(Box::new(named("ToolName"))),
                    ),
                    (
                        "staged_requested_deferred_names",
                        TypeRef::Set(Box::new(named("ToolName"))),
                    ),
                    ("active_revision", TypeRef::U64),
                    ("staged_revision", TypeRef::U64),
                    (
                        "requested_witnesses",
                        TypeRef::Map(
                            Box::new(named("ToolName")),
                            Box::new(named("ToolVisibilityWitness")),
                        ),
                    ),
                    (
                        "filter_witnesses",
                        TypeRef::Map(
                            Box::new(named("ToolName")),
                            Box::new(named("ToolVisibilityWitness")),
                        ),
                    ),
                ],
            ),
            (
                "SessionToolVisibilityDelta",
                vec![
                    ("previous_capability_base_filter", named("ToolFilter")),
                    ("current_capability_base_filter", named("ToolFilter")),
                    ("committed_visible_set_changed", TypeRef::Bool),
                    ("revision_bumped", TypeRef::Bool),
                ],
            ),
        ];
        let kernel = GeneratedMachineKernel::new_typed(schema.clone());
        for (name, expected_fields) in expected {
            let id = named_type_id(name);
            let binding = schema
                .record_metadata()
                .get(&id)
                .ok_or_else(|| format!("missing canonical record: {name}"))?;
            let declared_fields: Vec<_> = expected_fields
                .iter()
                .map(|(field, ty)| TypedRecordField::new(field, ty.clone()))
                .collect();
            if binding.fields != declared_fields {
                return Err(format!("canonical field domains differ: {name}"));
            }
            let ty = TypeRef::Named(id.clone());
            let default = kernel.default_value(&ty);
            let KernelValue::Named { type_name, value } = &default else {
                return Err(format!("canonical default is not nominal: {name}"));
            };
            let KernelValue::Map(fields) = value.as_ref() else {
                return Err(format!("canonical default is not a record: {name}"));
            };
            if type_name != &id
                || fields.len() != expected_fields.len()
                || !kernel.value_matches_type(&default, &ty)
            {
                return Err(format!("canonical record default is incomplete: {name}"));
            }
            for (field, field_ty) in expected_fields {
                if fields.get(&string_key(field)) != Some(&kernel.default_value(&field_ty)) {
                    return Err(format!("canonical field default differs: {name}.{field}"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn canonical_typed_factory_defaults_preserve_all_four_record_shapes() {
        qualify_canonical_session_record_defaults(&typed_meerkat_machine())
            .expect("all four canonical record defaults retain their complete field domains");
    }

    #[test]
    fn canonical_record_qualification_rejects_each_missing_overlay_without_injection() {
        let canonical = typed_meerkat_machine();
        for name in [
            "SessionLlmIdentity",
            "SessionLlmCapabilitySurface",
            "SessionToolVisibilityState",
            "SessionToolVisibilityDelta",
        ] {
            let mut records = canonical.record_metadata().clone();
            assert!(records.remove(&named_type_id(name)).is_some());
            // Partial overlays remain valid generic descriptors. They are not
            // silently repaired based on the machine or named type's name.
            let partial =
                meerkat_machine_schema::TypedMachineSchema::try_new(meerkat_machine(), records)
                    .expect("generic partial record overlays remain valid");
            assert_eq!(
                qualify_canonical_session_record_defaults(&partial),
                Err(format!("missing canonical record: {name}"))
            );
            assert_eq!(
                GeneratedMachineKernel::new_typed(partial)
                    .default_value(&TypeRef::Named(named_type_id(name))),
                named_string(name, "")
            );
        }
    }

    #[test]
    fn legacy_session_records_keep_string_defaults_and_matching() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        for name in [
            "SessionLlmIdentity",
            "SessionLlmCapabilitySurface",
            "SessionToolVisibilityState",
            "SessionToolVisibilityDelta",
        ] {
            let ty = TypeRef::Named(named_type_id(name));
            assert_eq!(kernel.default_value(&ty), named_string(name, ""));
            assert!(kernel.value_matches_type(&named_string(name, "legacy"), &ty));
        }
        assert!(!kernel.value_matches_type(
            &capability_surface(true),
            &TypeRef::Named(named_type_id("SessionLlmCapabilitySurface"))
        ));
    }

    #[test]
    fn legacy_constructor_preserves_compact_and_pretty_debug_shape() {
        // The released field layout, using a borrow only to share this fixture.
        #[derive(Debug)]
        struct GeneratedMachineKernel<'a> {
            schema: &'a meerkat_machine_schema::MachineSchema,
        }
        let schema = meerkat_machine();
        let expected = GeneratedMachineKernel { schema: &schema };
        let actual = super::GeneratedMachineKernel::new(expected.schema.clone());
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert_eq!(format!("{actual:#?}"), format!("{expected:#?}"));
    }

    #[test]
    fn legacy_and_typed_oracles_agree_on_shared_transition_and_refusal_rows() {
        let legacy = GeneratedMachineKernel::new(meerkat_machine());
        let typed = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let legacy_initial = legacy.initial_state().expect("legacy initial state");
        let typed_initial = typed.initial_state().expect("typed initial state");
        assert_eq!(legacy_initial, typed_initial);
        let initialize = KernelSignal {
            variant: signal_id("Initialize"),
            fields: BTreeMap::new(),
        };
        let legacy_initialized = legacy
            .transition_signal(&legacy_initial, &initialize)
            .expect("legacy initialization");
        let typed_initialized = typed
            .transition_signal(&typed_initial, &initialize)
            .expect("typed initialization");
        assert_eq!(legacy_initialized, typed_initialized);
        let register = KernelInput {
            variant: input_id("RegisterSession"),
            fields: BTreeMap::from([
                (
                    field_id("session_id"),
                    named_string("SessionId", "shared-session"),
                ),
                (field_id("runtime_epoch_id"), KernelValue::None),
                (
                    field_id("initial_run_start_holds"),
                    KernelValue::Set(BTreeSet::new()),
                ),
            ]),
        };
        let legacy_registered = legacy
            .transition(&legacy_initialized.next_state, &register)
            .expect("legacy registration");
        let typed_registered = typed
            .transition(&typed_initialized.next_state, &register)
            .expect("typed registration");
        assert_eq!(legacy_registered, typed_registered);
        let mut malformed = register;
        malformed
            .fields
            .insert(field_id("session_id"), KernelValue::U64(7));
        let legacy_refusal = legacy
            .transition(&legacy_initialized.next_state, &malformed)
            .expect_err("legacy malformed payload refusal");
        let typed_refusal = typed
            .transition(&typed_initialized.next_state, &malformed)
            .expect_err("typed malformed payload refusal");
        assert_eq!(legacy_refusal, typed_refusal);
        assert!(matches!(
            legacy_refusal,
            TransitionRefusal::InvalidInputPayload { .. }
        ));
        assert_eq!(legacy_initialized.next_state, typed_initialized.next_state);
    }

    fn capability_surface_status(variant: &str) -> KernelValue {
        KernelValue::NamedVariant {
            enum_name: enum_type_id("SessionLlmCapabilitySurfaceStatus"),
            variant: enum_variant_id(variant),
        }
    }

    fn visibility_state(
        capability_base_filter: KernelValue,
        active_revision: u64,
        staged_revision: u64,
    ) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("SessionToolVisibilityState"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("capability_base_filter".to_string()),
                    capability_base_filter,
                ),
                (
                    KernelValue::String("inherited_base_filter".to_string()),
                    tool_filter_all(),
                ),
                (
                    KernelValue::String("policy_base_filter".to_string()),
                    tool_filter_all(),
                ),
                (
                    KernelValue::String("active_filter".to_string()),
                    tool_filter_all(),
                ),
                (
                    KernelValue::String("staged_filter".to_string()),
                    tool_filter_all(),
                ),
                (
                    KernelValue::String("active_requested_deferred_names".to_string()),
                    KernelValue::Set(BTreeSet::new()),
                ),
                (
                    KernelValue::String("staged_requested_deferred_names".to_string()),
                    KernelValue::Set(BTreeSet::new()),
                ),
                (
                    KernelValue::String("active_revision".to_string()),
                    KernelValue::U64(active_revision),
                ),
                (
                    KernelValue::String("staged_revision".to_string()),
                    KernelValue::U64(staged_revision),
                ),
                (
                    KernelValue::String("requested_witnesses".to_string()),
                    KernelValue::Map(BTreeMap::new()),
                ),
                (
                    KernelValue::String("filter_witnesses".to_string()),
                    KernelValue::Map(BTreeMap::new()),
                ),
            ]))),
        }
    }

    fn visibility_delta(
        previous_capability_base_filter: KernelValue,
        current_capability_base_filter: KernelValue,
        committed_visible_set_changed: bool,
        revision_bumped: bool,
    ) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("SessionToolVisibilityDelta"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("previous_capability_base_filter".to_string()),
                    previous_capability_base_filter,
                ),
                (
                    KernelValue::String("current_capability_base_filter".to_string()),
                    current_capability_base_filter,
                ),
                (
                    KernelValue::String("committed_visible_set_changed".to_string()),
                    KernelValue::Bool(committed_visible_set_changed),
                ),
                (
                    KernelValue::String("revision_bumped".to_string()),
                    KernelValue::Bool(revision_bumped),
                ),
            ]))),
        }
    }

    fn schema_helper_bool(
        kernel: &GeneratedMachineKernel,
        helper: &str,
        args: Vec<KernelValue>,
    ) -> bool {
        let state = kernel.initial_state().expect("initial state");
        let helper_schema = kernel
            .context
            .schema
            .helpers
            .iter()
            .chain(kernel.context.schema.derived.iter())
            .find(|candidate| candidate.name == helper)
            .expect("schema helper should exist");
        let bindings = helper_schema
            .params
            .iter()
            .zip(args)
            .map(|(param, arg)| (param.name.as_str().to_owned(), arg))
            .collect::<BTreeMap<_, _>>();
        match kernel
            .eval_helper(
                &state,
                &bindings,
                helper_schema,
                &transition_id("ReconfigureSessionLlmIdentityIdle"),
            )
            .expect("schema helper should evaluate")
        {
            KernelValue::Bool(value) => value,
            other => panic!("expected bool helper result, got {other:?}"),
        }
    }

    fn visibility_witness(owner: &str) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("ToolVisibilityWitness"),
            value: Box::new(KernelValue::Map(BTreeMap::from([(
                KernelValue::String("last_seen_provenance".to_string()),
                KernelValue::Named {
                    type_name: named_type_id("ToolProvenance"),
                    value: Box::new(KernelValue::Map(BTreeMap::from([
                        (
                            KernelValue::String("kind".to_string()),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("ToolSourceKind"),
                                variant: enum_variant_id("Callback"),
                            },
                        ),
                        (
                            KernelValue::String("source_id".to_string()),
                            KernelValue::String(owner.to_string()),
                        ),
                    ]))),
                },
            )]))),
        }
    }

    fn assert_tool_name_expr_equality(
        kernel: &GeneratedMachineKernel,
        left: &KernelValue,
        right: &KernelValue,
        expected: bool,
    ) {
        use meerkat_machine_schema::Expr;

        // Negative controls deliberately alter the kernel's ToolName binding.
        // These expressions read only bindings; seed their unused state canonically.
        let state = GeneratedMachineKernel::new(meerkat_machine())
            .initial_state()
            .expect("canonical initial state");
        for (left, right) in [(left, right), (right, left)] {
            let bindings = BTreeMap::from([
                ("left".to_string(), left.clone()),
                ("right".to_string(), right.clone()),
            ]);
            let a = Box::new(Expr::Binding("left".into()));
            let b = Box::new(Expr::Binding("right".into()));
            for (expr, expected) in [
                (Expr::Eq(a.clone(), b.clone()), expected),
                (Expr::Neq(a, b), !expected),
            ] {
                assert_eq!(
                    kernel
                        .eval_expr(&state, &bindings, &expr, &transition_id("ToolNameProbe"))
                        .expect("comparison evaluates"),
                    KernelValue::Bool(expected),
                    "{expr:?}: {left:?} versus {right:?}"
                );
            }
        }
    }

    fn typed_tool_name_filter(variant: &str, names: &[&str]) -> KernelValue {
        KernelValue::Named {
            type_name: named_type_id("ToolFilter"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (string_key("tag"), KernelValue::String(variant.into())),
                (
                    string_key("names"),
                    KernelValue::Set(
                        names
                            .iter()
                            .map(|name| named_string("ToolName", name))
                            .collect(),
                    ),
                ),
            ]))),
        }
    }

    #[test]
    fn tool_name_string_expression_comparison_matches_canonical_rust_equality() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        for name in ["view_image", "other", ""] {
            for text in ["view_image", "other", ""] {
                let typed = meerkat_core::types::ToolName::new(name);
                let expected = typed == text;
                assert_eq!(expected, text == typed);
                assert_tool_name_expr_equality(
                    &kernel,
                    &named_string("ToolName", name),
                    &KernelValue::String(text.into()),
                    expected,
                );
            }
        }
    }

    #[test]
    fn tool_name_string_expression_comparison_rejects_noncanonical_shapes_and_bindings() {
        use meerkat_machine_schema::RustTypeAtom;

        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let text = KernelValue::String("view_image".into());
        for value in [
            named_string("SessionId", "view_image"),
            KernelValue::Named {
                type_name: named_type_id("ToolName"),
                value: Box::new(KernelValue::U64(1)),
            },
            KernelValue::Named {
                type_name: named_type_id("ToolName"),
                value: Box::new(named_string("SessionId", "view_image")),
            },
        ] {
            assert_tool_name_expr_equality(&kernel, &value, &text, false);
        }
        for replacement in [
            None,
            Some(RustTypeAtom::TypePath("other_crate::ToolName".into())),
            Some(RustTypeAtom::String),
        ] {
            // Tamper only with this private test context to pin the equality
            // guard itself. Public typed construction validates its inputs.
            let mut changed = kernel.clone();
            if let Some(atom) = replacement {
                changed
                    .context
                    .schema
                    .named_types
                    .iter_mut()
                    .find(|binding| binding.name.as_str() == "ToolName")
                    .expect("canonical ToolName binding")
                    .rust = atom;
            } else {
                changed
                    .context
                    .schema
                    .named_types
                    .retain(|binding| binding.name.as_str() != "ToolName");
            }
            assert_tool_name_expr_equality(
                &changed,
                &named_string("ToolName", "view_image"),
                &text,
                false,
            );
        }
    }

    #[test]
    fn public_typed_helper_equality_preserves_same_path_nominal_aliases() {
        use meerkat_machine_schema::{
            Expr, FieldDisclosure, FieldSchema, HelperSchema, NamedTypeBinding, TypedMachineSchema,
            TypedRecordMetadata,
        };

        for (type_name, equal) in [("ToolName", true), ("OtherToolName", false)] {
            let mut schema = meerkat_machine();
            schema.named_types.push(NamedTypeBinding::type_path(
                "OtherToolName",
                "meerkat_core::types::ToolName",
            ));
            let comparisons = [
                ("typed_alias_eq", false, false),
                ("typed_alias_neq", false, true),
                ("typed_alias_reverse_eq", true, false),
                ("typed_alias_reverse_neq", true, true),
            ];
            for (helper_name, reverse, negate) in comparisons {
                let named = Box::new(Expr::Binding("value".into()));
                let text = Box::new(Expr::String("view_image".into()));
                let (left, right) = if reverse {
                    (text, named)
                } else {
                    (named, text)
                };
                schema.helpers.push(HelperSchema {
                    name: helper_name.into(),
                    params: vec![FieldSchema {
                        name: field_id("value"),
                        ty: TypeRef::Named(named_type_id(type_name)),
                        disclosure: FieldDisclosure::Visible,
                    }],
                    returns: TypeRef::Bool,
                    body: if negate {
                        Expr::Neq(left, right)
                    } else {
                        Expr::Eq(left, right)
                    },
                });
            }
            // Public typed construction accepts consistent noncanonical descriptors.
            let typed = TypedMachineSchema::try_new(schema, TypedRecordMetadata::new())
                .expect("same Rust path with distinct nominal names is a valid typed descriptor");
            let kernel = GeneratedMachineKernel::new_typed(typed);
            let state = kernel.initial_state().expect("typed oracle state");
            let args = BTreeMap::from([(field_id("value"), named_string(type_name, "view_image"))]);
            for (helper_name, _, negate) in comparisons {
                assert_eq!(
                    kernel
                        .evaluate_helper(&state, helper_name, &args)
                        .expect("declared named argument and Bool helper result"),
                    KernelValue::Bool(equal != negate),
                    "{type_name}: {helper_name}",
                );
            }
        }
    }

    #[test]
    fn legacy_expression_equality_preserves_nominal_and_recursive_values() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let named = named_string("ToolName", "view_image");
        let plain = KernelValue::String("view_image".into());
        let nested = KernelValue::Map(BTreeMap::from([(
            string_key("items"),
            KernelValue::Seq(vec![super::option_some(named.clone())]),
        )]));
        let nested_plain = KernelValue::Map(BTreeMap::from([(
            string_key("items"),
            KernelValue::Seq(vec![super::option_some(plain.clone())]),
        )]));
        for (left, right, expected) in [
            (named.clone(), named.clone(), true),
            (named.clone(), named_string("ToolName", "other"), false),
            (
                named.clone(),
                named_string("SessionId", "view_image"),
                false,
            ),
            (named.clone(), plain.clone(), false),
            (plain.clone(), plain.clone(), true),
            (plain.clone(), KernelValue::String("other".into()), false),
            (nested.clone(), nested, true),
            (
                KernelValue::Map(BTreeMap::from([(
                    string_key("items"),
                    KernelValue::Seq(vec![super::option_some(named.clone())]),
                )])),
                nested_plain,
                false,
            ),
            (
                KernelValue::Set(BTreeSet::from([named.clone()])),
                KernelValue::Set(BTreeSet::from([plain.clone()])),
                false,
            ),
            (
                KernelValue::Map(BTreeMap::from([(named, KernelValue::Bool(true))])),
                KernelValue::Map(BTreeMap::from([(plain, KernelValue::Bool(true))])),
                false,
            ),
        ] {
            assert_tool_name_expr_equality(&kernel, &left, &right, expected);
        }
    }

    #[test]
    fn legacy_tool_name_allow_deny_helpers_keep_their_original_comparison() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        for (variant, expected_allows) in [("Allow", false), ("Deny", true)] {
            let filter = typed_tool_name_filter(variant, &["view_image"]);
            assert!(!schema_helper_bool(
                &kernel,
                "meerkat_session_llm_filter_has_view_image_only",
                vec![filter.clone()]
            ));
            assert_eq!(
                schema_helper_bool(
                    &kernel,
                    "meerkat_session_llm_filter_allows_view_image",
                    vec![filter]
                ),
                expected_allows
            );
        }
    }

    #[test]
    fn generic_typed_constructor_with_no_record_overlays_explicitly_opts_in() {
        let typed =
            meerkat_machine_schema::TypedMachineSchema::try_new(meerkat_machine(), BTreeMap::new())
                .expect(
                    "legacy components with no record overlays are a valid explicit typed input",
                );
        // Valid generic opt-in does not qualify as the complete canonical factory.
        assert!(qualify_canonical_session_record_defaults(&typed).is_err());
        let kernel = GeneratedMachineKernel::new_typed(typed);
        assert_tool_name_expr_equality(
            &kernel,
            &named_string("ToolName", "view_image"),
            &KernelValue::String("view_image".into()),
            true,
        );
    }

    #[test]
    fn tool_name_string_expression_comparison_preserves_nominal_collection_identity() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let named = named_string("ToolName", "view_image");
        let text = KernelValue::String("view_image".into());
        assert_ne!(named, text);
        assert_ne!(named.cmp(&text), std::cmp::Ordering::Equal);
        let set = BTreeSet::from([named.clone()]);
        assert!(!set.contains(&text));
        assert_eq!(BTreeSet::from([named.clone(), text.clone()]).len(), 2);
        let map = BTreeMap::from([(named.clone(), KernelValue::Bool(true))]);
        assert_eq!(map.get(&named), Some(&KernelValue::Bool(true)));
        assert_eq!(map.get(&text), None);
        assert_tool_name_expr_equality(
            &kernel,
            &KernelValue::Set(set),
            &KernelValue::Set(BTreeSet::from([text.clone()])),
            false,
        );
        assert_tool_name_expr_equality(
            &kernel,
            &KernelValue::Map(map),
            &KernelValue::Map(BTreeMap::from([(text, KernelValue::Bool(true))])),
            false,
        );
        assert_tool_name_expr_equality(&kernel, &named, &named, true);
    }

    #[test]
    fn tool_name_string_expression_comparison_drives_capability_and_visibility_helpers() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        for (filter, permits_image, is_image_only_deny) in [
            (tool_filter_all(), true, false),
            (
                typed_tool_name_filter("Allow", &["view_image"]),
                true,
                false,
            ),
            (typed_tool_name_filter("Allow", &["other"]), false, false),
            (typed_tool_name_filter("Deny", &["view_image"]), false, true),
            (typed_tool_name_filter("Deny", &["other"]), true, false),
            (
                typed_tool_name_filter("Deny", &["view_image", "other"]),
                false,
                false,
            ),
        ] {
            assert!(value_matches_type(
                &kernel.context,
                &filter,
                &TypeRef::Named(named_type_id("ToolFilter")),
            ));
            assert_eq!(
                schema_helper_bool(
                    &kernel,
                    "meerkat_session_llm_capability_base_filter_matches",
                    vec![capability_surface(false), filter.clone()],
                ),
                is_image_only_deny,
            );
            assert_eq!(
                schema_helper_bool(
                    &kernel,
                    "meerkat_session_llm_filter_allows_view_image",
                    vec![filter.clone()],
                ),
                permits_image,
            );
            for available in [false, true] {
                assert_eq!(
                    schema_helper_bool(
                        &kernel,
                        "meerkat_session_llm_visibility_state_allows_view_image",
                        vec![
                            KernelValue::Bool(available),
                            visibility_state(filter.clone(), 1, 2)
                        ],
                    ),
                    available && permits_image,
                );
            }
        }
        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_matches",
            vec![capability_surface(true), tool_filter_all()],
        ));
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_matches",
            vec![
                capability_surface(true),
                typed_tool_name_filter("Deny", &["view_image"])
            ],
        ));
    }

    #[test]
    fn tool_name_string_expression_comparison_preserves_typed_catalog_witness_joins() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let name = named_string("ToolName", "view_image");
        let witness = visibility_witness("owner-a");
        let witnesses = KernelValue::Map(BTreeMap::from([(name.clone(), witness.clone())]));
        let filter = typed_tool_name_filter("Deny", &["view_image"]);
        assert!(value_matches_type(
            &kernel.context,
            &witnesses,
            &TypeRef::Map(
                Box::new(TypeRef::Named(named_type_id("ToolName"))),
                Box::new(TypeRef::Named(named_type_id("ToolVisibilityWitness"))),
            ),
        ));
        assert!(schema_helper_bool(
            &kernel,
            "meerkat_tool_visibility_filter_has_catalog_witnesses",
            vec![filter.clone(), witnesses.clone(), witnesses.clone()],
        ));
        for bad_catalog in [
            KernelValue::Map(BTreeMap::new()),
            KernelValue::Map(BTreeMap::from([(string_key("view_image"), witness)])),
            KernelValue::Map(BTreeMap::from([(name, visibility_witness("owner-b"))])),
        ] {
            assert!(!schema_helper_bool(
                &kernel,
                "meerkat_tool_visibility_filter_has_catalog_witnesses",
                vec![filter.clone(), witnesses.clone(), bad_catalog],
            ));
        }
    }

    fn replace_visibility_state_input(filter_witnesses: KernelValue) -> KernelInput {
        replace_visibility_state_input_with_filters(
            tool_filter_all(),
            tool_filter_allow(&["secret"]),
            tool_filter_allow(&["secret"]),
            filter_witnesses,
        )
    }

    fn replace_visibility_state_input_with_filters(
        capability_base_filter: KernelValue,
        active_filter: KernelValue,
        staged_filter: KernelValue,
        filter_witnesses: KernelValue,
    ) -> KernelInput {
        KernelInput {
            variant: input_id("ReplaceVisibilityState"),
            fields: BTreeMap::from([
                (field_id("capability_base_filter"), capability_base_filter),
                (field_id("inherited_base_filter"), tool_filter_all()),
                (field_id("policy_base_filter"), tool_filter_all()),
                (field_id("active_filter"), active_filter),
                (field_id("staged_filter"), staged_filter),
                (field_id("active_revision"), KernelValue::U64(1)),
                (field_id("staged_revision"), KernelValue::U64(1)),
                (
                    field_id("active_deferred_names"),
                    KernelValue::Set(BTreeSet::new()),
                ),
                (
                    field_id("staged_deferred_names"),
                    KernelValue::Set(BTreeSet::new()),
                ),
                (
                    field_id("requested_witnesses"),
                    KernelValue::Map(BTreeMap::new()),
                ),
                (field_id("filter_witnesses"), filter_witnesses),
                (
                    field_id("active_deferred_authorities"),
                    KernelValue::Map(BTreeMap::new()),
                ),
                (
                    field_id("staged_deferred_authorities"),
                    KernelValue::Map(BTreeMap::new()),
                ),
            ]),
        }
    }

    fn replace_register_op_status_update(schema: &mut meerkat_machine_schema::MachineSchema) {
        let transition = schema
            .transitions
            .iter_mut()
            .find(|transition| transition.name.as_str() == "RegisterOpAcceptedIdle")
            .expect("RegisterOpAcceptedIdle transition");
        let update = transition
            .updates
            .iter_mut()
            .find(|update| {
                matches!(
                    update,
                    meerkat_machine_schema::Update::MapInsert { field, .. }
                        if field.as_str() == "op_statuses"
                )
            })
            .expect("op_statuses update");
        let meerkat_machine_schema::Update::MapInsert { value, .. } = update else {
            panic!("op_statuses update must be a map insert");
        };
        *value = meerkat_machine_schema::Expr::NamedVariant {
            enum_name: enum_type_id("OperationStatus"),
            variant: enum_variant_id("Launched"),
        };
    }

    fn add_invalid_register_op_effect_status(schema: &mut meerkat_machine_schema::MachineSchema) {
        let effect_variant = schema
            .effects
            .variants
            .iter_mut()
            .find(|variant| variant.name.as_str() == "SubmitOpEvent")
            .expect("SubmitOpEvent effect variant");
        effect_variant
            .fields
            .push(meerkat_machine_schema::FieldSchema {
                name: field_id("status"),
                ty: meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
                disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
            });

        let transition = schema
            .transitions
            .iter_mut()
            .find(|transition| transition.name.as_str() == "RegisterOpAcceptedIdle")
            .expect("RegisterOpAcceptedIdle transition");
        let effect = transition
            .emit
            .iter_mut()
            .find(|effect| effect.variant.as_str() == "SubmitOpEvent")
            .expect("SubmitOpEvent emit");
        effect.fields.insert(
            field_id("status"),
            meerkat_machine_schema::Expr::NamedVariant {
                enum_name: enum_type_id("OperationStatus"),
                variant: enum_variant_id("Launched"),
            },
        );
    }

    fn add_unbound_named_register_op_effect(schema: &mut meerkat_machine_schema::MachineSchema) {
        let effect_variant = schema
            .effects
            .variants
            .iter_mut()
            .find(|variant| variant.name.as_str() == "SubmitOpEvent")
            .expect("SubmitOpEvent effect variant");
        effect_variant
            .fields
            .push(meerkat_machine_schema::FieldSchema {
                name: field_id("unbound_runtime_id"),
                ty: meerkat_machine_schema::TypeRef::Named(named_type_id("UnboundRuntimeId")),
                disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
            });

        let transition = schema
            .transitions
            .iter_mut()
            .find(|transition| transition.name.as_str() == "RegisterOpAcceptedIdle")
            .expect("RegisterOpAcceptedIdle transition");
        let effect = transition
            .emit
            .iter_mut()
            .find(|effect| effect.variant.as_str() == "SubmitOpEvent")
            .expect("SubmitOpEvent emit");
        effect.fields.insert(
            field_id("unbound_runtime_id"),
            meerkat_machine_schema::Expr::String("runtime-1".to_string()),
        );
    }

    fn add_invalid_operation_status_helper(schema: &mut meerkat_machine_schema::MachineSchema) {
        schema.helpers.push(meerkat_machine_schema::HelperSchema {
            name: "invalid_operation_status".to_string(),
            params: Vec::new(),
            returns: meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
            body: meerkat_machine_schema::Expr::String("Launched".to_string()),
        });
    }

    fn add_unbound_named_helper(schema: &mut meerkat_machine_schema::MachineSchema) {
        schema.helpers.push(meerkat_machine_schema::HelperSchema {
            name: "unbound_runtime_id".to_string(),
            params: Vec::new(),
            returns: meerkat_machine_schema::TypeRef::Named(named_type_id("UnboundRuntimeId")),
            body: meerkat_machine_schema::Expr::String("runtime-1".to_string()),
        });
    }

    fn add_state_backed_operation_status_helper(
        schema: &mut meerkat_machine_schema::MachineSchema,
    ) {
        schema.helpers.push(meerkat_machine_schema::HelperSchema {
            name: "state_backed_operation_status".to_string(),
            params: vec![meerkat_machine_schema::FieldSchema {
                name: field_id("operation_id"),
                ty: meerkat_machine_schema::TypeRef::String,
                disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
            }],
            returns: meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
            body: meerkat_machine_schema::Expr::MapGet {
                map: Box::new(meerkat_machine_schema::Expr::Field(field_id("op_statuses"))),
                key: Box::new(meerkat_machine_schema::Expr::Binding(
                    "operation_id".to_string(),
                )),
            },
        });
    }

    fn add_wrong_domain_operation_kind_helper(schema: &mut meerkat_machine_schema::MachineSchema) {
        schema.helpers.push(meerkat_machine_schema::HelperSchema {
            name: "wrong_domain_operation_kind".to_string(),
            params: Vec::new(),
            returns: meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationKind")),
            body: meerkat_machine_schema::Expr::NamedVariant {
                enum_name: enum_type_id("OperationStatus"),
                variant: enum_variant_id("Running"),
            },
        });
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn every_catalog_machine_builds_an_initial_state() {
        for schema in canonical_machine_schemas() {
            let kernel = GeneratedMachineKernel::new(schema.clone());
            let state = kernel.initial_state().expect("initial state");
            assert_eq!(state.phase, schema.state.init.phase);
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn named_type_defaults_are_typed_kernel_values() {
        let schema = meerkat_machine();
        assert!(matches!(
            default_value_for_type(
                &schema,
                &meerkat_machine_schema::TypeRef::Named(named_type_id("AgentRuntimeId"))
            ),
            KernelValue::Named { type_name, value }
                if type_name == named_type_id("AgentRuntimeId")
                    && matches!(value.as_ref(), KernelValue::String(value) if value.is_empty())
        ));
        assert!(matches!(
            default_value_for_type(
                &schema,
                &meerkat_machine_schema::TypeRef::Named(named_type_id("FenceToken"))
            ),
            KernelValue::Named { type_name, value }
                if type_name == named_type_id("FenceToken")
                    && matches!(value.as_ref(), KernelValue::U64(0))
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn unbound_semantic_enum_state_domains_reject_unknown_values() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let mut state = kernel.initial_state().expect("initial state");
        state.fields.insert(
            field_id("run_step_dependency_modes"),
            KernelValue::Map(BTreeMap::from([(
                named_string("RunId", "run-1"),
                KernelValue::Map(BTreeMap::from([(
                    named_string("StepId", "step-1"),
                    KernelValue::NamedVariant {
                        enum_name: enum_type_id("DependencyMode"),
                        variant: enum_variant_id("Neither"),
                    },
                )])),
            )])),
        );

        let refusal = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input_id("Stop"),
                    fields: BTreeMap::new(),
                },
            )
            .expect_err("invalid DependencyMode state must be rejected before transitioning");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("run_step_dependency_modes"),
                    "state validation refusal should identify the bad field, got: {reason}"
                );
            }
            other => panic!("expected state validation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_unknown_kernel_values() {
        let schema = meerkat_machine();

        assert!(value_matches_type(
            &schema,
            &KernelValue::NamedVariant {
                enum_name: enum_type_id("OperationStatus"),
                variant: enum_variant_id("Running"),
            },
            &meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
        ));
        assert!(
            !value_matches_type(
                &schema,
                &KernelValue::NamedVariant {
                    enum_name: enum_type_id("OperationStatus"),
                    variant: enum_variant_id("Launched"),
                },
                &meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
            ),
            "unknown OperationStatus enum variants must not enter kernel state"
        );
        assert!(value_matches_type(
            &schema,
            &named_string("OperationStatus", "Running"),
            &meerkat_machine_schema::TypeRef::Named(named_type_id("OperationStatus")),
        ));
        assert!(
            !value_matches_type(
                &schema,
                &named_string("OperationStatus", "Launched"),
                &meerkat_machine_schema::TypeRef::Named(named_type_id("OperationStatus")),
            ),
            "unknown OperationStatus string values must not enter kernel state"
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn closed_dsl_domains_reject_unknown_kernel_values() {
        let schema = meerkat_machine();

        for (domain, valid, invalid) in [
            ("TurnPhase", "Ready", "Teleporting"),
            ("DrainPhase", "Running", "Paused"),
            ("DrainMode", "Timed", "Manual"),
            ("McpServerState", "Connected", "HalfOpen"),
            (
                "OperationTerminalOutcomeKind",
                "Completed",
                "PartiallyCompleted",
            ),
        ] {
            assert!(
                value_matches_type(
                    &schema,
                    &KernelValue::NamedVariant {
                        enum_name: enum_type_id(domain),
                        variant: enum_variant_id(valid),
                    },
                    &meerkat_machine_schema::TypeRef::Enum(enum_type_id(domain)),
                ),
                "{domain} should accept known enum variant `{valid}`"
            );
            assert!(
                !value_matches_type(
                    &schema,
                    &KernelValue::NamedVariant {
                        enum_name: enum_type_id(domain),
                        variant: enum_variant_id(invalid),
                    },
                    &meerkat_machine_schema::TypeRef::Enum(enum_type_id(domain)),
                ),
                "unknown {domain} enum variants must not enter kernel state"
            );
            assert!(
                value_matches_type(
                    &schema,
                    &named_string(domain, valid),
                    &meerkat_machine_schema::TypeRef::Named(named_type_id(domain)),
                ),
                "{domain} should accept known named string value `{valid}`"
            );
            assert!(
                !value_matches_type(
                    &schema,
                    &named_string(domain, invalid),
                    &meerkat_machine_schema::TypeRef::Named(named_type_id(domain)),
                ),
                "unknown {domain} string values must not enter kernel state"
            );
            assert!(
                value_matches_type(
                    &schema,
                    &KernelValue::NamedVariant {
                        enum_name: enum_type_id(domain),
                        variant: enum_variant_id(valid),
                    },
                    &meerkat_machine_schema::TypeRef::Named(named_type_id(domain)),
                ),
                "{domain} should accept known named variants for named-type fields"
            );
            assert!(
                !value_matches_type(
                    &schema,
                    &KernelValue::NamedVariant {
                        enum_name: enum_type_id(domain),
                        variant: enum_variant_id(invalid),
                    },
                    &meerkat_machine_schema::TypeRef::Named(named_type_id(domain)),
                ),
                "unknown {domain} named variants must not enter named-type state fields"
            );
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn typed_tool_filter_domain_rejects_arbitrary_string_values() {
        let schema = meerkat_machine();
        let tool_filter_ty = meerkat_machine_schema::TypeRef::Named(named_type_id("ToolFilter"));

        assert!(value_matches_type(
            &schema,
            &named_string("ToolFilter", "All"),
            &tool_filter_ty,
        ));
        assert!(value_matches_type(
            &schema,
            &KernelValue::NamedVariant {
                enum_name: enum_type_id("ToolFilter"),
                variant: enum_variant_id("All"),
            },
            &tool_filter_ty,
        ));
        assert!(
            !value_matches_type(
                &schema,
                &named_string("ToolFilter", "toolfilter_2"),
                &tool_filter_ty,
            ),
            "ToolFilter must not accept arbitrary generated placeholder strings"
        );
        assert!(
            !value_matches_type(
                &schema,
                &KernelValue::NamedVariant {
                    enum_name: enum_type_id("ToolFilter"),
                    variant: enum_variant_id("Bogus"),
                },
                &tool_filter_ty,
            ),
            "ToolFilter named variants must be constrained by the typed owner"
        );

        let tool_filter_payload = |tag: &str| KernelValue::Named {
            type_name: named_type_id("ToolFilter"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("tag".into()),
                    KernelValue::String(tag.to_owned()),
                ),
                (
                    KernelValue::String("names".into()),
                    KernelValue::Set(BTreeSet::from([KernelValue::String("tool-a".into())])),
                ),
            ]))),
        };
        let allow_payload = tool_filter_payload("Allow");
        let deny_payload = tool_filter_payload("Deny");
        assert!(value_matches_type(&schema, &allow_payload, &tool_filter_ty));
        assert!(value_matches_type(&schema, &deny_payload, &tool_filter_ty));

        let mut no_structural_schema = schema.clone();
        no_structural_schema
            .named_types
            .iter_mut()
            .find(|binding| binding.name.as_str() == "ToolFilter")
            .expect("ToolFilter binding")
            .rust = meerkat_machine_schema::RustTypeAtom::TypePathEnum {
            path: "crate::catalog::dsl::meerkat_machine::ToolFilter".to_string(),
            unit_variants: vec![enum_variant_id("All")],
            structural_variants: Vec::new(),
        };
        assert!(
            !value_matches_type(&no_structural_schema, &allow_payload, &tool_filter_ty),
            "structural ToolFilter payloads must be authorized by TypePathEnum metadata"
        );

        let mut alternate_schema = schema.clone();
        alternate_schema
            .named_types
            .iter_mut()
            .find(|binding| binding.name.as_str() == "ToolFilter")
            .expect("ToolFilter binding")
            .rust = meerkat_machine_schema::RustTypeAtom::TypePathEnum {
            path: "crate::catalog::dsl::meerkat_machine::ToolFilter".to_string(),
            unit_variants: vec![enum_variant_id("Only")],
            structural_variants: vec![
                meerkat_machine_schema::TypePathEnumStructuralVariant::string_set("Allow", "names"),
                meerkat_machine_schema::TypePathEnumStructuralVariant::string_set("Deny", "names"),
            ],
        };
        assert!(
            !value_matches_type(
                &alternate_schema,
                &named_string("ToolFilter", "All"),
                &tool_filter_ty,
            ),
            "ToolFilter unit strings must be authorized by TypePathEnum metadata"
        );
        assert!(
            !value_matches_type(
                &alternate_schema,
                &KernelValue::NamedVariant {
                    enum_name: enum_type_id("ToolFilter"),
                    variant: enum_variant_id("All"),
                },
                &tool_filter_ty,
            ),
            "ToolFilter named variants must be authorized by TypePathEnum metadata"
        );
        assert!(
            value_matches_type(&alternate_schema, &allow_payload, &tool_filter_ty),
            "structural ToolFilter payloads remain validated by shape after the typed owner authorizes the domain"
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn missing_named_type_bindings_fail_closed_in_kernel_matching() {
        let mut schema = meerkat_machine();
        schema
            .named_types
            .retain(|binding| binding.name.as_str() != "OperationStatus");

        assert!(
            !value_matches_type(
                &schema,
                &named_string("OperationStatus", "Running"),
                &meerkat_machine_schema::TypeRef::Named(named_type_id("OperationStatus")),
            ),
            "missing named-type bindings must not fall back to arbitrary string matching"
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn numeric_widths_are_distinct_bounded_domains_in_kernel_matching() {
        let schema = meerkat_machine();

        // Structural leg: a `u32` field rejects values outside u32 width.
        assert!(value_matches_type(
            &schema,
            &KernelValue::U64(u64::from(u32::MAX)),
            &meerkat_machine_schema::TypeRef::U32,
        ));
        assert!(
            !value_matches_type(
                &schema,
                &KernelValue::U64(u64::from(u32::MAX) + 1),
                &meerkat_machine_schema::TypeRef::U32,
            ),
            "u32 fields must reject values wider than u32 fail-closed"
        );

        // Named-atom leg: a named type bound to a narrow numeric atom enforces
        // the same width instead of collapsing into a generic U64 domain.
        for (atom, max) in [
            (meerkat_machine_schema::RustTypeAtom::U8, u64::from(u8::MAX)),
            (
                meerkat_machine_schema::RustTypeAtom::U16,
                u64::from(u16::MAX),
            ),
            (
                meerkat_machine_schema::RustTypeAtom::U32,
                u64::from(u32::MAX),
            ),
        ] {
            let mut narrow_schema = schema.clone();
            narrow_schema
                .named_types
                .iter_mut()
                .find(|binding| binding.name.as_str() == "OperationStatus")
                .expect("OperationStatus binding")
                .rust = atom.clone();
            let narrow_ty =
                meerkat_machine_schema::TypeRef::Named(named_type_id("OperationStatus"));
            assert!(
                value_matches_type(
                    &narrow_schema,
                    &named_u64("OperationStatus", max),
                    &narrow_ty
                ),
                "{atom:?} named atoms must accept in-width values"
            );
            assert!(
                !value_matches_type(
                    &narrow_schema,
                    &named_u64("OperationStatus", max + 1),
                    &narrow_ty,
                ),
                "{atom:?} named atoms must reject out-of-width values fail-closed"
            );
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn missing_named_type_bindings_do_not_default_to_arbitrary_strings() {
        let schema = meerkat_machine();
        let unbound_ty = meerkat_machine_schema::TypeRef::Named(named_type_id("UnboundRuntimeId"));
        let default = default_value_for_type(&schema, &unbound_ty);

        assert!(
            matches!(
                default,
                KernelValue::Named {
                    ref type_name,
                    ref value,
                }
                    if type_name.as_str() == "UnboundRuntimeId"
                        && matches!(value.as_ref(), KernelValue::None)
            ),
            "unbound named-type defaults must not manufacture arbitrary string values"
        );
        assert!(
            !value_matches_type(&schema, &default, &unbound_ty),
            "unbound named-type defaults must fail closed when checked"
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn missing_named_type_bindings_fail_initial_state_validation() {
        let mut schema = meerkat_machine();
        schema
            .state
            .fields
            .push(meerkat_machine_schema::FieldSchema {
                name: field_id("unbound_runtime_id"),
                ty: meerkat_machine_schema::TypeRef::Named(named_type_id("UnboundRuntimeId")),
                disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
            });

        let refusal = GeneratedMachineKernel::new(schema)
            .initial_state()
            .expect_err("missing named binding must invalidate generated default state");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("unbound_runtime_id"),
                    "state validation refusal should identify the unbound field, got: {reason}"
                );
            }
            other => panic!("expected initial-state evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn missing_named_type_bindings_fail_helper_return_validation() {
        let mut schema = meerkat_machine();
        add_unbound_named_helper(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");

        let refusal = kernel
            .evaluate_helper(&state, "unbound_runtime_id", &BTreeMap::new())
            .expect_err("missing named binding must invalidate helper returns");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("unbound_runtime_id") && reason.contains("return value"),
                    "helper refusal should identify the unbound helper return, got: {reason}"
                );
            }
            other => panic!("expected helper return evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn missing_named_type_bindings_fail_effect_validation() {
        let mut schema = meerkat_machine();
        add_unbound_named_register_op_effect(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");

        let refusal = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterOp"),
                    fields: BTreeMap::from([
                        (field_id("operation_id"), KernelValue::String("op-1".into())),
                        (
                            field_id("kind"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("OperationKind"),
                                variant: enum_variant_id("BackgroundToolOp"),
                            },
                        ),
                        (field_id("source"), KernelValue::None),
                        (field_id("max_concurrent"), KernelValue::None),
                    ]),
                },
            )
            .expect_err("missing named binding must invalidate emitted effect payloads");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("SubmitOpEvent") && reason.contains("unbound_runtime_id"),
                    "effect refusal should identify the unbound payload field, got: {reason}"
                );
            }
            other => panic!("expected effect payload evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn constrained_enum_state_default_uses_first_allowed_variant() {
        let mut schema = meerkat_machine();
        schema
            .state
            .fields
            .push(meerkat_machine_schema::FieldSchema {
                name: field_id("defaulted_status"),
                ty: meerkat_machine_schema::TypeRef::Enum(enum_type_id("OperationStatus")),
                disclosure: meerkat_machine_schema::FieldDisclosure::Visible,
            });

        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel
            .initial_state()
            .expect("constrained enum default should be a valid state value");

        let status = state
            .fields
            .get(&field_id("defaulted_status"))
            .expect("defaulted status field");
        assert!(
            matches!(
                status,
                KernelValue::NamedVariant { enum_name, variant }
                    if enum_name.as_str() == "OperationStatus" && variant.as_str() == "Absent"
            ),
            "defaulted OperationStatus should use first allowed variant, got {status:?}"
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_unknown_transition_update_value() {
        let mut schema = meerkat_machine();
        replace_register_op_status_update(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");

        let refusal = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterOp"),
                    fields: BTreeMap::from([
                        (field_id("operation_id"), KernelValue::String("op-1".into())),
                        (
                            field_id("kind"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("OperationKind"),
                                variant: enum_variant_id("BackgroundToolOp"),
                            },
                        ),
                        (field_id("source"), KernelValue::None),
                        (field_id("max_concurrent"), KernelValue::None),
                    ]),
                },
            )
            .expect_err("invalid OperationStatus update must not enter state");
        assert!(matches!(refusal, TransitionRefusal::EvaluationError { .. }));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_unknown_effect_payload_value() {
        let mut schema = meerkat_machine();
        add_invalid_register_op_effect_status(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");

        let refusal = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterOp"),
                    fields: BTreeMap::from([
                        (field_id("operation_id"), KernelValue::String("op-1".into())),
                        (
                            field_id("kind"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("OperationKind"),
                                variant: enum_variant_id("BackgroundToolOp"),
                            },
                        ),
                        (field_id("source"), KernelValue::None),
                        (field_id("max_concurrent"), KernelValue::None),
                    ]),
                },
            )
            .expect_err("invalid OperationStatus effect payload must not be returned");
        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("SubmitOpEvent") && reason.contains("status"),
                    "effect payload refusal should identify the bad field, got: {reason}"
                );
            }
            other => panic!("expected effect payload evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_unknown_existing_state_before_transition_matching() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");
        let mut invalid_state = initialized.next_state;
        invalid_state.fields.insert(
            field_id("op_statuses"),
            KernelValue::Map(BTreeMap::from([(
                KernelValue::String("op-1".into()),
                KernelValue::NamedVariant {
                    enum_name: enum_type_id("OperationStatus"),
                    variant: enum_variant_id("Launched"),
                },
            )])),
        );
        invalid_state.phase = phase_id("NoTransitionPhase");

        let refusal = kernel
            .transition(
                &invalid_state,
                &KernelInput {
                    variant: input_id("RegisterOp"),
                    fields: BTreeMap::from([
                        (field_id("operation_id"), KernelValue::String("op-2".into())),
                        (
                            field_id("kind"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("OperationKind"),
                                variant: enum_variant_id("BackgroundToolOp"),
                            },
                        ),
                        (field_id("source"), KernelValue::None),
                        (field_id("max_concurrent"), KernelValue::None),
                    ]),
                },
            )
            .expect_err("invalid existing OperationStatus state must be rejected before matching");
        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("op_statuses"),
                    "state validation refusal should identify the bad field, got: {reason}"
                );
            }
            other => panic!("expected state validation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_unknown_helper_return_value() {
        let mut schema = meerkat_machine();
        add_invalid_operation_status_helper(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");

        let refusal = kernel
            .evaluate_helper(&state, "invalid_operation_status", &BTreeMap::new())
            .expect_err("invalid OperationStatus helper return must not be exposed");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("invalid_operation_status") && reason.contains("return value"),
                    "helper return refusal should identify the bad helper, got: {reason}"
                );
            }
            other => panic!("expected helper return evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_status_rejects_state_backed_helper_return_value() {
        let mut schema = meerkat_machine();
        add_state_backed_operation_status_helper(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let mut state = kernel.initial_state().expect("initial state");
        state.fields.insert(
            field_id("op_statuses"),
            KernelValue::Map(BTreeMap::from([(
                KernelValue::String("op-bad".to_string()),
                KernelValue::NamedVariant {
                    enum_name: enum_type_id("OperationStatus"),
                    variant: enum_variant_id("Launched"),
                },
            )])),
        );

        let refusal = kernel
            .evaluate_helper(
                &state,
                "state_backed_operation_status",
                &BTreeMap::from([(
                    field_id("operation_id"),
                    KernelValue::String("op-bad".to_string()),
                )]),
            )
            .expect_err("state-backed invalid OperationStatus helper return must not be exposed");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("state_backed_operation_status")
                        && reason.contains("return value"),
                    "helper return refusal should identify the bad helper, got: {reason}"
                );
            }
            other => panic!("expected helper return evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn operation_kind_rejects_wrong_domain_helper_return_value() {
        let mut schema = meerkat_machine();
        add_wrong_domain_operation_kind_helper(&mut schema);
        let kernel = GeneratedMachineKernel::new(schema);
        let state = kernel.initial_state().expect("initial state");

        let refusal = kernel
            .evaluate_helper(&state, "wrong_domain_operation_kind", &BTreeMap::new())
            .expect_err("wrong-domain OperationKind helper return must not be exposed");

        match refusal {
            TransitionRefusal::EvaluationError { reason, .. } => {
                assert!(
                    reason.contains("wrong_domain_operation_kind")
                        && reason.contains("return value"),
                    "helper return refusal should identify the bad helper, got: {reason}"
                );
            }
            other => panic!("expected helper return evaluation error, got {other:?}"),
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_rejects_unknown_input_variant() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let state = kernel.initial_state().expect("initial state");
        let refusal = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input_id("DoesNotExist"),
                    fields: BTreeMap::new(),
                },
            )
            .expect_err("unknown input variant should fail");
        assert!(matches!(
            refusal,
            TransitionRefusal::UnknownInputVariant { .. }
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_prepare_bindings_rejects_bad_payload_types() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");
        let registered = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterSession"),
                    // Every DECLARED field must be present: the kernel refuses an
                    // input missing one, so the registration-owned runtime epoch
                    // belongs in the fixture even when it registers epochlessly.
                    fields: BTreeMap::from([
                        (
                            field_id("session_id"),
                            named_string("SessionId", "session-1"),
                        ),
                        (field_id("runtime_epoch_id"), KernelValue::None),
                        (
                            field_id("initial_run_start_holds"),
                            KernelValue::Set(BTreeSet::new()),
                        ),
                    ]),
                },
            )
            .expect("register session");
        let refusal = kernel
            .transition(
                &registered.next_state,
                &KernelInput {
                    variant: input_id("PrepareBindings"),
                    fields: BTreeMap::from([
                        (field_id("agent_runtime_id"), KernelValue::U64(7)),
                        (field_id("fence_token"), named_u64("FenceToken", 3)),
                        (field_id("generation"), named_u64("Generation", 1)),
                    ]),
                },
            )
            .expect_err("invalid runtime id payload should fail");
        assert!(matches!(
            refusal,
            TransitionRefusal::InvalidInputPayload { .. }
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_visibility_replacement_kernel_helper_rejects_missing_filter_witness() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");
        let registered = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterSession"),
                    // Every DECLARED field must be present: the kernel refuses an
                    // input missing one, so the registration-owned runtime epoch
                    // belongs in the fixture even when it registers epochlessly.
                    fields: BTreeMap::from([
                        (
                            field_id("session_id"),
                            named_string("SessionId", "session-1"),
                        ),
                        (field_id("runtime_epoch_id"), KernelValue::None),
                        (
                            field_id("initial_run_start_holds"),
                            KernelValue::Set(BTreeSet::new()),
                        ),
                    ]),
                },
            )
            .expect("register session");
        let mut registered_state = registered.next_state.clone();
        registered_state.fields.insert(
            field_id("current_session_capability_base_filter"),
            tool_filter_all(),
        );
        registered_state = kernel
            .transition(
                &registered_state,
                &KernelInput {
                    variant: input_id("ReplaceFilterToolAuthorityCatalog"),
                    fields: BTreeMap::from([(
                        field_id("catalog"),
                        KernelValue::Map(BTreeMap::from([(
                            KernelValue::String("secret".to_string()),
                            visibility_witness("callback:test"),
                        )])),
                    )]),
                },
            )
            .expect("filter authority catalog should be generated before visibility replacement")
            .next_state;

        let refusal = kernel
            .transition(
                &registered_state,
                &replace_visibility_state_input(KernelValue::Map(BTreeMap::new())),
            )
            .expect_err("missing filter witness must reject visibility replacement");
        assert!(
            matches!(refusal, TransitionRefusal::NoMatchingTransition { .. }),
            "expected guard rejection through no matching transition, got {refusal:?}"
        );

        let accepted = kernel
            .transition(
                &registered_state,
                &replace_visibility_state_input(KernelValue::Map(BTreeMap::from([(
                    KernelValue::String("secret".to_string()),
                    visibility_witness("callback:test"),
                )]))),
            )
            .expect("filter witness should satisfy generated visibility replacement authority");
        assert_eq!(
            accepted.transition,
            transition_id("ReplaceVisibilityStateIdle")
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_visibility_replacement_requires_generated_capability_surface_authority() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let deny_view_image = tool_filter_deny(&["view_image"]);

        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_hydrated_capability_base_filter_matches",
            vec![
                super::option_some(capability_surface(false)),
                capability_surface_status("Resolved"),
                deny_view_image.clone(),
            ],
        ));
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_hydrated_capability_base_filter_matches",
            vec![
                super::option_some(capability_surface(false)),
                capability_surface_status("Resolved"),
                tool_filter_all(),
            ],
        ));
        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_hydrated_capability_base_filter_matches",
            vec![
                KernelValue::None,
                capability_surface_status("Unresolved"),
                tool_filter_all(),
            ],
        ));
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_hydrated_capability_base_filter_matches",
            vec![
                KernelValue::None,
                capability_surface_status("Unresolved"),
                deny_view_image.clone(),
            ],
        ));
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_replacement_matches",
            vec![
                KernelValue::None,
                capability_surface_status("Unresolved"),
                tool_filter_all(),
                deny_view_image.clone(),
            ],
        ));
        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_replacement_matches",
            vec![
                super::option_some(capability_surface(false)),
                capability_surface_status("Resolved"),
                tool_filter_all(),
                deny_view_image,
            ],
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_llm_reconfigure_kernel_helpers_reject_bad_visibility_plan() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let all_filter = tool_filter_all();
        let deny_view_image = tool_filter_deny(&["view_image"]);

        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_matches",
            vec![capability_surface(false), deny_view_image.clone()],
        ));
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_capability_base_filter_matches",
            vec![capability_surface(false), all_filter.clone()],
        ));

        let previous_visibility = visibility_state(all_filter.clone(), 2, 5);
        let accepted_next_visibility = visibility_state(deny_view_image.clone(), 6, 7);
        let accepted_delta =
            visibility_delta(all_filter.clone(), deny_view_image.clone(), true, true);
        assert!(schema_helper_bool(
            &kernel,
            "meerkat_session_llm_visibility_reconfigure_plan_matches",
            vec![
                previous_visibility.clone(),
                accepted_next_visibility,
                all_filter.clone(),
                deny_view_image.clone(),
                KernelValue::Bool(true),
                KernelValue::Bool(true),
                KernelValue::Bool(false),
                KernelValue::U64(2),
                KernelValue::U64(5),
                KernelValue::U64(6),
                accepted_delta,
            ],
        ));

        let bad_revision_visibility = visibility_state(deny_view_image.clone(), 3, 5);
        let bad_revision_delta =
            visibility_delta(all_filter.clone(), deny_view_image.clone(), true, true);
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_visibility_reconfigure_plan_matches",
            vec![
                previous_visibility.clone(),
                bad_revision_visibility,
                all_filter.clone(),
                deny_view_image.clone(),
                KernelValue::Bool(true),
                KernelValue::Bool(true),
                KernelValue::Bool(false),
                KernelValue::U64(2),
                KernelValue::U64(5),
                KernelValue::U64(3),
                bad_revision_delta,
            ],
        ));

        let accepted_next_visibility = visibility_state(deny_view_image.clone(), 6, 7);
        let bad_delta = visibility_delta(all_filter, deny_view_image.clone(), true, false);
        assert!(!schema_helper_bool(
            &kernel,
            "meerkat_session_llm_visibility_reconfigure_plan_matches",
            vec![
                previous_visibility,
                accepted_next_visibility,
                tool_filter_all(),
                deny_view_image,
                KernelValue::Bool(true),
                KernelValue::Bool(true),
                KernelValue::Bool(false),
                KernelValue::U64(2),
                KernelValue::U64(5),
                KernelValue::U64(6),
                bad_delta,
            ],
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn mob_spawn_and_submit_work_transitions_execute() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let state = kernel.initial_state().expect("initial state");
        assert_eq!(state.phase, phase_id("Running"));
        let profile_material_digest = "profile.worker.1";
        let authorized = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input_id("AuthorizeSpawnProfile"),
                    fields: BTreeMap::from([
                        (
                            field_id("agent_identity"),
                            named_string("AgentIdentity", "agent.worker"),
                        ),
                        (
                            field_id("profile_name"),
                            KernelValue::String("worker".to_owned()),
                        ),
                        (
                            field_id("model"),
                            KernelValue::String("test-model".to_owned()),
                        ),
                        (
                            field_id("profile_material_digest"),
                            KernelValue::String(profile_material_digest.to_owned()),
                        ),
                        (
                            field_id("tool_config_digest"),
                            KernelValue::String("tool-config.worker.1".to_owned()),
                        ),
                        (
                            field_id("skills_digest"),
                            KernelValue::String("skills.worker.1".to_owned()),
                        ),
                        (field_id("provider_params_digest"), KernelValue::None),
                        (field_id("output_schema_digest"), KernelValue::None),
                        (field_id("external_addressable"), KernelValue::Bool(false)),
                        (field_id("resolved_spec_digest"), KernelValue::None),
                    ]),
                },
            )
            .expect("authorize spawn profile");
        assert_eq!(
            authorized.transition,
            transition_id("AuthorizeSpawnProfileRunning")
        );
        // Spawn-exec ladder step 1: `BeginSpawnExec` opens the per-identity
        // phase and emits nothing.
        let opened = kernel
            .transition(
                &authorized.next_state,
                &KernelInput {
                    variant: input_id("BeginSpawnExec"),
                    fields: BTreeMap::from([
                        (
                            field_id("agent_identity"),
                            named_string("AgentIdentity", "agent.worker"),
                        ),
                        (
                            field_id("agent_runtime_id"),
                            named_string("AgentRuntimeId", "runtime.worker.1"),
                        ),
                        (field_id("fence_token"), named_u64("FenceToken", 41)),
                        (field_id("generation"), named_u64("Generation", 0)),
                        (
                            field_id("profile_material_digest"),
                            KernelValue::String(profile_material_digest.to_owned()),
                        ),
                        (field_id("external_addressable"), KernelValue::Bool(false)),
                        (
                            field_id("runtime_mode"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("SpawnPolicyRuntimeMode"),
                                variant: enum_variant_id("AutonomousHost"),
                            },
                        ),
                        (
                            field_id("bridge_session_id"),
                            option_some(named_string("SessionId", "bridge.worker.1")),
                        ),
                        (field_id("replacing"), KernelValue::None),
                        (field_id("placement"), KernelValue::None),
                        (field_id("workgraph_required"), KernelValue::Bool(false)),
                        (field_id("rust_bundles_present"), KernelValue::Bool(false)),
                        (
                            field_id("per_spawn_external_tools_present"),
                            KernelValue::Bool(false),
                        ),
                        (
                            field_id("mob_default_external_tools_present"),
                            KernelValue::Bool(false),
                        ),
                        (
                            field_id("default_llm_client_override_present"),
                            KernelValue::Bool(false),
                        ),
                        (
                            field_id("host_surface_mcp_allowlist_present"),
                            KernelValue::Bool(false),
                        ),
                        (
                            field_id("inherited_tool_filter_present"),
                            KernelValue::Bool(false),
                        ),
                        (field_id("shell_env_present"), KernelValue::Bool(false)),
                        (field_id("mcp_stdio_env_present"), KernelValue::Bool(false)),
                        (
                            field_id("mcp_http_headers_present"),
                            KernelValue::Bool(false),
                        ),
                        (field_id("memory_required"), KernelValue::Bool(false)),
                        (field_id("mcp_required"), KernelValue::Bool(false)),
                        (field_id("resume_session_id"), KernelValue::None),
                        (field_id("placed_spawn_id"), KernelValue::None),
                        (field_id("placed_provision_operation_id"), KernelValue::None),
                        (
                            field_id("placed_operation_owner_session_id"),
                            KernelValue::None,
                        ),
                        (
                            field_id("effective_profile_override_present"),
                            KernelValue::Bool(false),
                        ),
                        (
                            field_id("effective_model_override_present"),
                            KernelValue::Bool(false),
                        ),
                        (field_id("entry_custody"), KernelValue::Bool(false)),
                        (field_id("created_custody"), KernelValue::Bool(false)),
                        (
                            field_id("member_work_orders_required"),
                            KernelValue::Bool(false),
                        ),
                    ]),
                },
            )
            .expect("begin spawn exec");
        assert_eq!(opened.transition, transition_id("BeginSpawnExecFresh"));
        assert_eq!(opened.next_state.phase, phase_id("Running"));

        // Spawn-exec ladder step 2: `CommitSpawnMembership` establishes the
        // live member and emits `RequestRuntimeBinding` (the membership effect
        // the renamed-from-`Spawn` transition carries).
        let running = kernel
            .transition(
                &opened.next_state,
                &KernelInput {
                    variant: input_id("CommitSpawnMembership"),
                    fields: BTreeMap::from([
                        (
                            field_id("agent_identity"),
                            named_string("AgentIdentity", "agent.worker"),
                        ),
                        (
                            field_id("agent_runtime_id"),
                            named_string("AgentRuntimeId", "runtime.worker.1"),
                        ),
                        (field_id("fence_token"), named_u64("FenceToken", 41)),
                        (field_id("generation"), named_u64("Generation", 0)),
                        (
                            field_id("profile_material_digest"),
                            KernelValue::String(profile_material_digest.to_owned()),
                        ),
                        (field_id("external_addressable"), KernelValue::Bool(false)),
                        (
                            field_id("runtime_mode"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("SpawnPolicyRuntimeMode"),
                                variant: enum_variant_id("AutonomousHost"),
                            },
                        ),
                        // W3-H-1: realtime-binding fields. `replacing` is None
                        // (no prior binding) so the Fresh branch fires.
                        (
                            field_id("bridge_session_id"),
                            option_some(named_string("SessionId", "bridge.worker.1")),
                        ),
                        (field_id("replacing"), KernelValue::None),
                        (field_id("member_peer_endpoint"), KernelValue::None),
                        (field_id("spec_digest_echo"), KernelValue::None),
                        (field_id("ack_engine_version"), KernelValue::None),
                        (field_id("placed_spawn_id"), KernelValue::None),
                        (field_id("provision_operation_id"), KernelValue::None),
                        (
                            field_id("definition_wiring_exempt"),
                            KernelValue::Bool(false),
                        ),
                    ]),
                },
            )
            .expect("commit spawn membership");
        assert_eq!(
            running.transition,
            transition_id("CommitSpawnMembershipFresh")
        );
        assert_eq!(running.next_state.phase, phase_id("Running"));
        assert!(
            running
                .effects
                .iter()
                .any(|effect| effect.variant == effect_id("RequestRuntimeBinding"))
        );
        let submitted = kernel
            .transition(
                &running.next_state,
                &KernelInput {
                    variant: input_id("SubmitWork"),
                    fields: BTreeMap::from([
                        (
                            field_id("agent_identity"),
                            named_string("AgentIdentity", "agent.worker"),
                        ),
                        (
                            field_id("agent_runtime_id"),
                            named_string("AgentRuntimeId", "runtime.worker.1"),
                        ),
                        (field_id("fence_token"), named_u64("FenceToken", 41)),
                        (field_id("work_id"), named_string("WorkId", "work-1")),
                        (
                            field_id("origin"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("WorkOrigin"),
                                variant: enum_variant_id("Internal"),
                            },
                        ),
                        (
                            field_id("content_attribution"),
                            KernelValue::NamedVariant {
                                enum_name: enum_type_id("WorkContentAttribution"),
                                variant: enum_variant_id("Conversational"),
                            },
                        ),
                        (field_id("expected_session_id"), KernelValue::None),
                    ]),
                },
            )
            .expect("submit work");
        assert_eq!(
            submitted.transition,
            transition_id("SubmitWorkRunningInternal")
        );
        // SubmitMemberWork effect was removed (unimplemented route to MeerkatMachine).
        assert!(
            !submitted
                .effects
                .iter()
                .any(|effect| effect.variant == effect_id("SubmitMemberWork"))
        );
        assert_eq!(
            submitted
                .next_state
                .fields
                .get(&field_id("active_run_count")),
            Some(&KernelValue::U64(0))
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_live_open_transition_matches_only_the_registered_typed_session() {
        let kernel = GeneratedMachineKernel::new_typed(typed_meerkat_machine());
        let state = kernel.initial_state().expect("initial state");
        let initialized = kernel
            .transition_signal(
                &state,
                &KernelSignal {
                    variant: signal_id("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("initialize");
        let registered = kernel
            .transition(
                &initialized.next_state,
                &KernelInput {
                    variant: input_id("RegisterSession"),
                    fields: BTreeMap::from([
                        (
                            field_id("session_id"),
                            named_string("SessionId", "session-a"),
                        ),
                        (field_id("runtime_epoch_id"), KernelValue::None),
                        (
                            field_id("initial_run_start_holds"),
                            KernelValue::Set(BTreeSet::new()),
                        ),
                    ]),
                },
            )
            .expect("register typed session");
        let live_open = |session_id: &str, channel_id: &str| KernelInput {
            variant: input_id("ResolveLiveOpenAdmission"),
            fields: BTreeMap::from([
                (
                    field_id("session_id"),
                    KernelValue::String(session_id.to_string()),
                ),
                (
                    field_id("channel_id"),
                    KernelValue::String(channel_id.to_string()),
                ),
                (field_id("llm_identity"), llm_identity()),
                (field_id("member_turn_reasoning"), KernelValue::None),
            ]),
        };

        let matching = kernel
            .transition(&registered.next_state, &live_open("session-a", "channel-a"))
            .expect("matching live/open session");
        assert_eq!(
            matching.transition,
            transition_id("ResolveLiveOpenAdmissionAcceptedIdle")
        );
        assert!(matching.effects.iter().any(|effect| {
            effect.variant == effect_id("LiveOpenAdmissionResolved")
                && effect.fields.get(&field_id("admitted")) == Some(&KernelValue::Bool(true))
        }));
        let Some(KernelValue::Map(active_channels)) = matching
            .next_state
            .fields
            .get(&field_id("live_active_channel_by_session"))
        else {
            panic!("live/open acceptance must preserve the generated session/channel binding");
        };
        assert_eq!(
            active_channels.get(&KernelValue::String("session-a".to_string())),
            Some(&KernelValue::String("channel-a".to_string()))
        );

        let refusal = kernel
            .transition(&registered.next_state, &live_open("session-b", "channel-b"))
            .expect_err("mismatched live/open session must not select an admission transition");
        assert!(matches!(
            refusal,
            TransitionRefusal::NoMatchingTransition { .. }
        ));
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_session_id_native_helper_executes() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let transition = transition_id("ResolveLiveOpenAdmissionAcceptedIdle");
        let current = option_some(named_string("SessionId", "session-a"));

        for (candidate, expected) in [("session-a", true), ("session-b", false)] {
            assert_eq!(
                kernel
                    .eval_native_helper(
                        "meerkat_machine_session_id_matches_string",
                        vec![current.clone(), KernelValue::String(candidate.to_string())],
                        &transition,
                    )
                    .expect("typed session/string comparison"),
                KernelValue::Bool(expected)
            );
        }
        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_session_id_matches_string",
                    vec![
                        option_some(KernelValue::String("session-a".to_string())),
                        KernelValue::String("session-a".to_string()),
                    ],
                    &transition,
                )
                .expect("natural string-shaped SessionId comparison"),
            KernelValue::Bool(true)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_session_id_matches_string",
                    vec![
                        KernelValue::None,
                        KernelValue::String("session-a".to_string())
                    ],
                    &transition,
                )
                .expect("absent current session"),
            KernelValue::Bool(false)
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_live_bridge_retirement_filter_helpers_are_operation_scoped() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let transition = transition_id("RetireSettledLiveBridgeOperation");
        let retired = named_string("OperationId", "operation.retired");
        let retained = named_string("OperationId", "operation.retained");
        let retired_authority = KernelValue::String("authority.retired".to_string());
        let retained_authority = KernelValue::String("authority.retained".to_string());
        let unowned_authority = KernelValue::String("authority.unowned".to_string());
        let operation_by_authority = KernelValue::Map(BTreeMap::from([
            (retired_authority.clone(), retired.clone()),
            (retained_authority.clone(), retained),
        ]));
        let rows = KernelValue::Map(BTreeMap::from([
            (
                retired_authority.clone(),
                KernelValue::String("drop".to_string()),
            ),
            (
                retained_authority.clone(),
                KernelValue::String("keep".to_string()),
            ),
            (
                unowned_authority.clone(),
                KernelValue::String("keep-unowned".to_string()),
            ),
        ]));

        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_live_bridge_authority_rows_without_operation",
                    vec![rows, operation_by_authority.clone(), retired.clone()],
                    &transition,
                )
                .expect("filter operation-owned authority rows"),
            KernelValue::Map(BTreeMap::from([
                (
                    retained_authority.clone(),
                    KernelValue::String("keep".to_string())
                ),
                (
                    unowned_authority.clone(),
                    KernelValue::String("keep-unowned".to_string())
                ),
            ]))
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_live_bridge_authorities_without_operation",
                    vec![
                        KernelValue::Set(BTreeSet::from([
                            retired_authority,
                            retained_authority.clone(),
                            unowned_authority.clone(),
                        ])),
                        operation_by_authority,
                        retired,
                    ],
                    &transition,
                )
                .expect("filter operation-owned authority set"),
            KernelValue::Set(BTreeSet::from([retained_authority, unowned_authority]))
        );
    }

    /// The run contributor count, as the join guard reads it: every input
    /// associated with the run that is staged for it or, in a resumed run,
    /// applied by one of its committed rounds. A queued, consumed or other
    /// run's input does not count.
    #[allow(clippy::expect_used)]
    #[test]
    fn meerkat_run_contributor_count_counts_staged_and_applied_contributors() {
        let kernel = GeneratedMachineKernel::new(meerkat_machine());
        let transition = transition_id("JoinLiveBoundaryDurableAppendRunning");
        let run = named_string("RunId", "run-a");
        let other_run = named_string("RunId", "run-b");
        let phase = |variant: &str| KernelValue::NamedVariant {
            enum_name: enum_type_id("InputPhase"),
            variant: enum_variant_id(variant),
        };
        let input = |id: &str| KernelValue::String(id.to_string());
        let run_associations = KernelValue::Map(BTreeMap::from([
            (input("staged"), run.clone()),
            (input("applied"), run.clone()),
            (input("pending-consumption"), run.clone()),
            (input("consumed"), run.clone()),
            (input("other-run"), other_run),
        ]));
        let input_phases = KernelValue::Map(BTreeMap::from([
            (input("staged"), phase("Staged")),
            (input("applied"), phase("Applied")),
            (
                input("pending-consumption"),
                phase("AppliedPendingConsumption"),
            ),
            (input("consumed"), phase("Consumed")),
            (input("other-run"), phase("Staged")),
            (input("queued"), phase("Queued")),
        ]));
        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_run_contributor_count",
                    vec![run_associations, input_phases, run],
                    &transition,
                )
                .expect("count the run's contributors"),
            KernelValue::U64(3)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "meerkat_machine_run_contributor_limit",
                    Vec::new(),
                    &transition,
                )
                .expect("the contributor bound"),
            KernelValue::U64(256)
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn symbolic_binding_helpers_execute_in_the_kernel_with_typed_tombstones() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let state = kernel.initial_state().expect("state");
        let identity = named_string("AgentIdentity", "member.a");
        let host = named_string("HostId", "host.a");
        let generations = [None, Some(0), Some(1), Some(2), Some(u64::MAX)];
        let mut checked = 0;
        for placed in [false, true] {
            for generation in generations {
                for host_generation in generations {
                    for phase in [None, Some("Requested"), Some("Bound")] {
                        for tombstone in generations {
                            let map = |entry: Option<(KernelValue, KernelValue)>| {
                                KernelValue::Map(entry.into_iter().collect())
                            };
                            let placement = map(placed.then(|| (identity.clone(), host.clone())));
                            let current =
                                map(generation
                                    .map(|value| (identity.clone(), KernelValue::U64(value))));
                            let host_generations = map(host_generation
                                .map(|value| (host.clone(), KernelValue::U64(value))));
                            let phases = map(phase.map(|variant| {
                                (
                                    host.clone(),
                                    KernelValue::NamedVariant {
                                        enum_name: EnumTypeId::parse("HostBindPhase")
                                            .expect("enum type"),
                                        variant: EnumVariantId::parse(variant)
                                            .expect("enum variant"),
                                    },
                                )
                            }));
                            // Construct the expected record independently of the native
                            // constructor exercised inside the symbolic revoked helper.
                            let revocations = KernelValue::Set(
                                tombstone
                                    .map(|value| KernelValue::Named {
                                        type_name: named_type_id("HostBindingGenerationTombstone"),
                                        value: Box::new(KernelValue::Map(BTreeMap::from([
                                            (super::string_key("host_id"), host.clone()),
                                            (
                                                super::string_key("binding_generation"),
                                                KernelValue::U64(value),
                                            ),
                                        ]))),
                                    })
                                    .into_iter()
                                    .collect(),
                            );
                            let mut args = BTreeMap::from([
                                (field_id("member_placement"), placement),
                                (field_id("current_binding_generations"), current),
                                (field_id("host_bind_phase"), phases),
                                (field_id("agent_identity"), identity.clone()),
                            ]);
                            args.insert(field_id("host_binding_generations"), host_generations);
                            let active = kernel
                                .evaluate_helper(
                                    &state,
                                    "mob_machine_placed_carrier_binding_active",
                                    &args,
                                )
                                .expect("active helper");
                            args.remove(&field_id("host_binding_generations"));
                            args.insert(field_id("confirmed_revocations"), revocations);
                            let revoked = kernel
                                .evaluate_helper(
                                    &state,
                                    "mob_machine_placed_carrier_binding_confirmed_revoked",
                                    &args,
                                )
                                .expect("revoked helper");
                            let valid_generation =
                                placed && generation.is_some_and(|value| value > 0);
                            assert_eq!(
                                active,
                                KernelValue::Bool(
                                    valid_generation
                                        && phase == Some("Bound")
                                        && host_generation == generation
                                )
                            );
                            assert_eq!(
                                revoked,
                                KernelValue::Bool(
                                    valid_generation
                                        && phase != Some("Bound")
                                        && tombstone == generation
                                )
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 750);
    }

    #[test]
    fn mob_wave_g2_native_helpers_execute() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("BeginSpawnExecFresh");
        let agent_a = named_string("AgentIdentity", "agent.a");
        let agent_b = named_string("AgentIdentity", "agent.b");
        let runtime_a = named_string("AgentRuntimeId", "runtime.a");

        let fresh = kernel
            .eval_native_helper(
                "mob_machine_next_respawn_generation",
                vec![KernelValue::Map(BTreeMap::new()), agent_a.clone()],
                &transition,
            )
            .expect("fresh generation");
        assert_eq!(fresh, option_some(named_u64("Generation", 0)));

        let successor = kernel
            .eval_native_helper(
                "mob_machine_next_respawn_generation",
                vec![
                    KernelValue::Map(BTreeMap::from([(
                        agent_a.clone(),
                        named_u64("Generation", 7),
                    )])),
                    agent_a.clone(),
                ],
                &transition,
            )
            .expect("successor generation");
        assert_eq!(successor, option_some(named_u64("Generation", 8)));

        let exhausted = kernel
            .eval_native_helper(
                "mob_machine_next_respawn_generation",
                vec![
                    KernelValue::Map(BTreeMap::from([(
                        agent_a.clone(),
                        named_u64("Generation", u64::MAX),
                    )])),
                    agent_a.clone(),
                ],
                &transition,
            )
            .expect("exhausted generation");
        assert_eq!(exhausted, KernelValue::None);

        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_u64_is_exact_successor",
                    vec![KernelValue::U64(7), KernelValue::U64(8)],
                    &transition,
                )
                .expect("plain exact successor"),
            KernelValue::Bool(true)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_u64_is_exact_successor",
                    vec![KernelValue::U64(u64::MAX), KernelValue::U64(0)],
                    &transition,
                )
                .expect("plain successor exhaustion"),
            KernelValue::Bool(false)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_optional_u64_is_exact_successor",
                    vec![KernelValue::U64(7), option_some(KernelValue::U64(8))],
                    &transition,
                )
                .expect("optional exact successor"),
            KernelValue::Bool(true)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_optional_u64_is_exact_successor",
                    vec![KernelValue::U64(u64::MAX), option_some(KernelValue::U64(0))],
                    &transition,
                )
                .expect("optional successor exhaustion"),
            KernelValue::Bool(false)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_optional_u64_is_exact_successor",
                    vec![KernelValue::U64(7), KernelValue::None],
                    &transition,
                )
                .expect("optional missing successor"),
            KernelValue::Bool(false)
        );

        let identity_to_runtime = KernelValue::Map(BTreeMap::from([(agent_a.clone(), runtime_a)]));
        let no_entries = KernelValue::Map(BTreeMap::new());
        let no_names = KernelValue::Set(BTreeSet::new());
        let desired = KernelValue::Set(BTreeSet::from([agent_a.clone(), agent_b.clone()]));
        let members_to_spawn = kernel
            .eval_native_helper(
                "mob_machine_members_to_spawn",
                vec![
                    identity_to_runtime.clone(),
                    no_entries.clone(),
                    no_names.clone(),
                    no_names.clone(),
                    desired.clone(),
                ],
                &transition,
            )
            .expect("members to spawn");
        assert_eq!(
            members_to_spawn,
            KernelValue::Set(BTreeSet::from([agent_b.clone()]))
        );
        let members_to_retire = kernel
            .eval_native_helper(
                "mob_machine_members_to_retire",
                vec![
                    identity_to_runtime.clone(),
                    no_entries.clone(),
                    no_names.clone(),
                    KernelValue::Set(BTreeSet::from([agent_b.clone()])),
                    KernelValue::Bool(true),
                ],
                &transition,
            )
            .expect("members to retire");
        assert_eq!(
            members_to_retire,
            KernelValue::Set(BTreeSet::from([agent_a.clone()]))
        );
        let retirement_disabled = kernel
            .eval_native_helper(
                "mob_machine_members_to_retire",
                vec![
                    identity_to_runtime.clone(),
                    no_entries.clone(),
                    no_names.clone(),
                    desired.clone(),
                    KernelValue::Bool(false),
                ],
                &transition,
            )
            .expect("retirement disabled");
        assert_eq!(retirement_disabled, KernelValue::Set(BTreeSet::new()));
        // An identity entry is never spawned or retired by a worker
        // reconcile: agent.a, bound and an entry, is spared from retirement,
        // and agent.b, desired and an entry, is not spawned.
        let declared = KernelValue::NamedVariant {
            enum_name: enum_type_id("IdentityEntryOrigin"),
            variant: enum_variant_id("Declared"),
        };
        let entries = KernelValue::Map(BTreeMap::from([
            (agent_a.clone(), declared.clone()),
            (agent_b.clone(), declared),
        ]));
        let entries_spawned = kernel
            .eval_native_helper(
                "mob_machine_members_to_spawn",
                vec![
                    identity_to_runtime.clone(),
                    entries.clone(),
                    no_names.clone(),
                    no_names.clone(),
                    desired.clone(),
                ],
                &transition,
            )
            .expect("members to spawn over entries");
        assert_eq!(entries_spawned, KernelValue::Set(BTreeSet::new()));
        let entries_retired = kernel
            .eval_native_helper(
                "mob_machine_members_to_retire",
                vec![
                    identity_to_runtime.clone(),
                    entries,
                    no_names.clone(),
                    KernelValue::Set(BTreeSet::new()),
                    KernelValue::Bool(true),
                ],
                &transition,
            )
            .expect("members to retire over entries");
        assert_eq!(entries_retired, KernelValue::Set(BTreeSet::new()));
        // Nor a reserved name: agent.b, desired and removed (its tombstone)
        // or unreadable, is not spawned, and agent.a, bound and unreadable,
        // is not retired.
        let only_b = KernelValue::Set(BTreeSet::from([agent_b.clone()]));
        let tombstone_spawned = kernel
            .eval_native_helper(
                "mob_machine_members_to_spawn",
                vec![
                    identity_to_runtime.clone(),
                    no_entries.clone(),
                    only_b.clone(),
                    no_names.clone(),
                    desired.clone(),
                ],
                &transition,
            )
            .expect("members to spawn over a tombstone");
        assert_eq!(tombstone_spawned, KernelValue::Set(BTreeSet::new()));
        let unreadable_spawned = kernel
            .eval_native_helper(
                "mob_machine_members_to_spawn",
                vec![
                    identity_to_runtime.clone(),
                    no_entries.clone(),
                    no_names.clone(),
                    only_b,
                    desired,
                ],
                &transition,
            )
            .expect("members to spawn over an unreadable name");
        assert_eq!(unreadable_spawned, KernelValue::Set(BTreeSet::new()));
        let unreadable_retired = kernel
            .eval_native_helper(
                "mob_machine_members_to_retire",
                vec![
                    identity_to_runtime,
                    no_entries,
                    KernelValue::Set(BTreeSet::from([agent_a.clone()])),
                    no_names,
                    KernelValue::Bool(true),
                ],
                &transition,
            )
            .expect("members to retire over an unreadable name");
        assert_eq!(unreadable_retired, KernelValue::Set(BTreeSet::new()));

        // A destroy abandons the next sessions of the FreshSession rotations
        // only: agent.b's same-session rotation names its own session.
        let rotation_target = |variant: &str| KernelValue::NamedVariant {
            enum_name: enum_type_id("RotationTarget"),
            variant: enum_variant_id(variant),
        };
        let abandoned = kernel
            .eval_native_helper(
                "mob_machine_fresh_rotation_sessions",
                vec![
                    KernelValue::Map(BTreeMap::from([
                        (agent_a.clone(), named_string("SessionId", "session.next")),
                        (agent_b.clone(), named_string("SessionId", "session.own")),
                    ])),
                    KernelValue::Map(BTreeMap::from([
                        (agent_a.clone(), rotation_target("FreshSession")),
                        (agent_b.clone(), rotation_target("SameSession")),
                    ])),
                ],
                &transition,
            )
            .expect("fresh rotation sessions");
        assert_eq!(
            abandoned,
            KernelValue::Map(BTreeMap::from([(
                agent_a.clone(),
                named_string("SessionId", "session.next")
            )]))
        );

        let obligation = kernel
            .eval_native_helper(
                "mob_machine_placed_cleanup_obligation",
                vec![
                    agent_a.clone(),
                    named_string("PlacedSpawnId", "spawn.a"),
                    named_u64("Generation", 8),
                    named_u64("FenceToken", 41),
                    KernelValue::String("provision.a".to_owned()),
                    named_string("SessionId", "session.a"),
                    KernelValue::NamedVariant {
                        enum_name: enum_type_id("PlacedSpawnCarrierExpectedPhase"),
                        variant: enum_variant_id("Committed"),
                    },
                ],
                &transition,
            )
            .expect("placed cleanup obligation");
        let obligations = KernelValue::Set(BTreeSet::from([obligation.clone()]));
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_placed_cleanup_absent_for_identity",
                    vec![obligations.clone(), agent_a],
                    &transition,
                )
                .expect("matching cleanup identity"),
            KernelValue::Bool(false)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_placed_cleanup_absent_for_identity",
                    vec![obligations, KernelValue::String("agent.b".to_owned())],
                    &transition,
                )
                .expect("bare nonmatching cleanup identity"),
            KernelValue::Bool(true)
        );

        let malformed_obligation = KernelValue::Map(BTreeMap::new());
        assert!(matches!(
            kernel.eval_native_helper(
                "mob_machine_placed_cleanup_absent_for_identity",
                vec![
                    KernelValue::Set(BTreeSet::from([malformed_obligation])),
                    agent_b,
                ],
                &transition,
            ),
            Err(TransitionRefusal::EvaluationError { .. })
        ));
    }

    /// The widest member snapshot of a mob's operator instruction records:
    /// the shared records plus the most any one member holds of its own, in
    /// records and in Active body bytes, as the machine-schema authority
    /// counts them. A slot whose kind is no longer Member counts as shared
    /// even while the member map still names it.
    #[allow(clippy::expect_used)]
    #[test]
    fn mob_instruction_widest_snapshot_counts_shared_plus_one_members_own() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("SetOperatorInstructionNew");
        let slot = |name: &str| KernelValue::String(name.to_owned());
        let kind = |variant: &str| KernelValue::NamedVariant {
            enum_name: enum_type_id("InstructionTargetKind"),
            variant: enum_variant_id(variant),
        };
        let effect = |variant: &str| KernelValue::NamedVariant {
            enum_name: enum_type_id("InstructionEffect"),
            variant: enum_variant_id(variant),
        };
        let agent = |name: &str| named_string("AgentIdentity", name);
        let kinds = KernelValue::Map(BTreeMap::from([
            (slot("mob"), kind("Mob")),
            (slot("profile"), kind("Profile")),
            (slot("a1"), kind("Member")),
            (slot("a2"), kind("Member")),
            (slot("b1"), kind("Member")),
            (slot("was-member"), kind("Mob")),
        ]));
        let members = KernelValue::Map(BTreeMap::from([
            (slot("a1"), agent("agent.a")),
            (slot("a2"), agent("agent.a")),
            (slot("b1"), agent("agent.b")),
            (slot("was-member"), agent("agent.b")),
        ]));
        let effects = KernelValue::Map(BTreeMap::from([
            (slot("mob"), effect("Active")),
            (slot("profile"), effect("Absent")),
            (slot("a1"), effect("Active")),
            (slot("a2"), effect("Absent")),
            (slot("b1"), effect("Active")),
            (slot("was-member"), effect("Active")),
        ]));
        let bytes = KernelValue::Map(BTreeMap::from([
            (slot("mob"), KernelValue::U64(100)),
            (slot("profile"), KernelValue::U64(0)),
            (slot("a1"), KernelValue::U64(7)),
            (slot("a2"), KernelValue::U64(0)),
            (slot("b1"), KernelValue::U64(30)),
            (slot("was-member"), KernelValue::U64(1000)),
        ]));
        // Three shared records (mob, profile, was-member) and two of agent a.
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_widest_snapshot_slots",
                    vec![kinds.clone(), members.clone()],
                    &transition,
                )
                .expect("widest snapshot slots"),
            KernelValue::U64(5)
        );
        // 1100 shared Active bytes and agent b's 30.
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_widest_snapshot_active_bytes",
                    vec![
                        effects.clone(),
                        bytes.clone(),
                        kinds.clone(),
                        members.clone()
                    ],
                    &transition,
                )
                .expect("widest snapshot active bytes"),
            KernelValue::U64(1130)
        );
        let empty = || KernelValue::Map(BTreeMap::new());
        // With a write applied: the widest snapshot of the maps the write
        // leaves.
        let write_slots = |written: &str, kind_after: &str, member: KernelValue| {
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_write_snapshot_slots",
                    vec![
                        kinds.clone(),
                        members.clone(),
                        slot(written),
                        kind(kind_after),
                        member,
                    ],
                    &transition,
                )
                .expect("write snapshot slots")
        };
        let to = |name: &str| option_some(agent(name));
        // A new record of agent b: three shared and agent b's two.
        assert_eq!(
            write_slots("b2", "Member", to("agent.b")),
            KernelValue::U64(5)
        );
        // A first record of agent c: agent a's snapshot stays the widest.
        assert_eq!(
            write_slots("c1", "Member", to("agent.c")),
            KernelValue::U64(5)
        );
        // Agent a's record moves to agent b: three shared and agent b's two.
        assert_eq!(
            write_slots("a1", "Member", to("agent.b")),
            KernelValue::U64(5)
        );
        // A new shared record: four shared and agent a's two, the widest.
        assert_eq!(
            write_slots("s2", "Mob", KernelValue::None),
            KernelValue::U64(6)
        );
        // Agent a's record becomes shared: four shared and one own at most.
        assert_eq!(
            write_slots("a1", "Profile", KernelValue::None),
            KernelValue::U64(5)
        );
        // The slot that was a member's becomes agent b's again.
        assert_eq!(
            write_slots("was-member", "Member", to("agent.b")),
            KernelValue::U64(4)
        );
        // A new record for agent b and its forks: a fork of agent b may be
        // seated under agent a's name, so the widest snapshot is three
        // shared, agent a's two and the one agent b's forks take.
        assert_eq!(
            write_slots("b2", "MemberAndForks", to("agent.b")),
            KernelValue::U64(6)
        );
        // A record for a member and its forks counts once for the member
        // itself: no name is its own fork.
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_widest_snapshot_slots",
                    vec![
                        KernelValue::Map(BTreeMap::from([(slot("x"), kind("MemberAndForks"))])),
                        KernelValue::Map(BTreeMap::from([(slot("x"), agent("agent.a"))])),
                    ],
                    &transition,
                )
                .expect("one record for a member and its forks"),
            KernelValue::U64(1)
        );
        let write_bytes = |written: &str, body: u64, kind_after: &str, member: KernelValue| {
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_write_snapshot_active_bytes",
                    vec![
                        effects.clone(),
                        bytes.clone(),
                        kinds.clone(),
                        members.clone(),
                        slot(written),
                        KernelValue::U64(body),
                        kind(kind_after),
                        member,
                    ],
                    &transition,
                )
                .expect("write snapshot active bytes")
        };
        // 1100 shared Active bytes, agent b's 30 and the new 50.
        assert_eq!(
            write_bytes("b2", 50, "Member", to("agent.b")),
            KernelValue::U64(1180)
        );
        // A new revision of agent a's Active record: agent b's 30 stay the
        // most any one name holds.
        assert_eq!(
            write_bytes("a1", 9, "Member", to("agent.a")),
            KernelValue::U64(1130)
        );
        // A revoked record written again counts at its new body: agent a
        // holds 12, agent b's 30 stay the most.
        assert_eq!(
            write_bytes("a2", 5, "Member", to("agent.a")),
            KernelValue::U64(1130)
        );
        // A new shared body: 1600 shared and agent b's 30, the widest.
        assert_eq!(
            write_bytes("s2", 500, "Mob", KernelValue::None),
            KernelValue::U64(1630)
        );
        // Agent a's record moves to agent b.
        assert_eq!(
            write_bytes("a1", 9, "Member", to("agent.b")),
            KernelValue::U64(1139)
        );
        // Agent a's record becomes one for agent a and its forks: a fork of
        // agent a seated under agent b's name holds agent b's 30 and the 9.
        assert_eq!(
            write_bytes("a1", 9, "MemberAndForks", to("agent.a")),
            KernelValue::U64(1139)
        );
        assert_eq!(
            kernel
                .eval_native_helper(
                    "mob_machine_instruction_widest_snapshot_slots",
                    vec![empty(), empty()],
                    &transition,
                )
                .expect("no record"),
            KernelValue::U64(0)
        );
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn mob_next_minted_generation_reads_the_highwater() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("BeginSpawnExecFresh");
        let agent = named_string("AgentIdentity", "agent.a");
        let generations = |value: Option<u64>| {
            KernelValue::Map(
                value
                    .map(|value| (agent.clone(), named_u64("Generation", value)))
                    .into_iter()
                    .collect(),
            )
        };
        let mint = |retained: Option<u64>, highwater: Option<u64>| {
            kernel
                .eval_native_helper(
                    "mob_machine_next_minted_generation",
                    vec![generations(retained), generations(highwater), agent.clone()],
                    &transition,
                )
                .expect("minted generation")
        };
        assert_eq!(mint(None, None), option_some(named_u64("Generation", 0)));
        assert_eq!(mint(Some(7), None), option_some(named_u64("Generation", 8)));
        assert_eq!(mint(None, Some(5)), option_some(named_u64("Generation", 6)));
        // A store whose post-reset epoch reused generation 2 mints above the
        // pre-reset high-water, not above the reused generation.
        assert_eq!(
            mint(Some(2), Some(5)),
            option_some(named_u64("Generation", 6))
        );
        assert_eq!(
            mint(Some(9), Some(5)),
            option_some(named_u64("Generation", 10))
        );
        assert_eq!(mint(None, Some(u64::MAX)), KernelValue::None);
    }

    // These controls call the helper directly. Public transitions validate
    // malformed state records before dispatch and cannot cover these refusals.
    #[test]
    fn mob_revoke_host_native_helper_rejects_non_kickoff_obligation_tags() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("RevokeHost");
        let evaluate = |type_name: &str, custody_index: usize| {
            let obligation = KernelValue::Named {
                type_name: named_type_id(type_name),
                value: Box::new(KernelValue::Map(BTreeMap::from([(
                    KernelValue::String("host_id".into()),
                    named_string("HostId", "host-a"),
                )]))),
            };
            let mut args = vec![
                KernelValue::Set(BTreeSet::new()),
                KernelValue::Set(BTreeSet::new()),
                named_string("HostId", "host-a"),
            ];
            args[custody_index] = KernelValue::Set(BTreeSet::from([obligation]));
            kernel.eval_native_helper(
                "mob_machine_placed_kickoff_custody_absent_for_host",
                args,
                &transition,
            )
        };

        for custody_index in 0..2 {
            assert_eq!(
                evaluate("PlacedKickoffObligation", custody_index)
                    .expect("a correctly tagged obligation reaches the host comparison"),
                KernelValue::Bool(false)
            );
            let refusal = evaluate("PlacedCleanupObligation", custody_index)
                .expect_err("the same record with another nominal tag must be refused");
            assert!(matches!(
                refusal,
                TransitionRefusal::EvaluationError { reason, .. }
                    if reason == "mob_machine_placed_kickoff_custody_absent_for_host expected PlacedKickoffObligation"
            ));
        }
    }

    #[test]
    fn mob_revoke_host_native_helper_rejects_non_host_identity_tags() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("RevokeHost");
        let evaluate = |obligation_host: KernelValue, target_host: KernelValue| {
            let obligation = KernelValue::Named {
                type_name: named_type_id("PlacedKickoffObligation"),
                value: Box::new(KernelValue::Map(BTreeMap::from([(
                    KernelValue::String("host_id".into()),
                    obligation_host,
                )]))),
            };
            kernel.eval_native_helper(
                "mob_machine_placed_kickoff_custody_absent_for_host",
                vec![
                    KernelValue::Set(BTreeSet::from([obligation])),
                    KernelValue::Set(BTreeSet::new()),
                    target_host,
                ],
                &transition,
            )
        };

        for host in [
            named_string("HostId", "host-a"),
            KernelValue::String("host-a".into()),
        ] {
            assert_eq!(
                evaluate(host.clone(), named_string("HostId", "host-a"))
                    .expect("a HostId or its natural string representation is accepted"),
                KernelValue::Bool(false)
            );
            assert_eq!(
                evaluate(named_string("HostId", "host-a"), host)
                    .expect("the target accepts the same HostId representations"),
                KernelValue::Bool(false)
            );
        }
        let refusal = evaluate(
            named_string("AgentIdentity", "host-a"),
            named_string("HostId", "host-a"),
        )
        .expect_err("a different nominal tag is not an obligation HostId");
        assert!(matches!(
            refusal,
            TransitionRefusal::EvaluationError { reason, .. }
                if reason == "mob_machine_placed_kickoff_custody_absent_for_host expected an obligation with HostId"
        ));
        let refusal = evaluate(
            named_string("HostId", "host-a"),
            named_string("AgentIdentity", "host-a"),
        )
        .expect_err("a different nominal tag is not a target HostId");
        assert!(matches!(
            refusal,
            TransitionRefusal::EvaluationError { reason, .. }
                if reason == "mob_machine_placed_kickoff_custody_absent_for_host expected HostId"
        ));
    }

    // Call these helpers directly: transition_signal rejects malformed payloads
    // before native-helper dispatch, so those public rows cannot cover this seam.
    #[test]
    fn mob_member_peer_endpoint_native_helper_rejects_incomplete_record() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("member_endpoint_type_probe");
        let evaluate = |fields: BTreeMap<KernelValue, KernelValue>| {
            kernel.eval_native_helper(
                "mob_machine_member_peer_endpoint_peer_id",
                vec![KernelValue::Named {
                    type_name: named_type_id("MemberPeerEndpoint"),
                    value: Box::new(KernelValue::Map(fields)),
                }],
                &transition,
            )
        };
        let mut fields = BTreeMap::from([
            (
                KernelValue::String("name".into()),
                named_string("PeerName", "mob/worker/peer-a"),
            ),
            (
                KernelValue::String("peer_id".into()),
                named_string("PeerId", "peer-a"),
            ),
            (
                KernelValue::String("address".into()),
                named_string("PeerAddress", "tcp://member.test:4200"),
            ),
            (
                KernelValue::String("signing_key".into()),
                named_string("PeerSigningKey", "member-key"),
            ),
            (
                KernelValue::String("transport".into()),
                named_string("PeerTransportKind", "Tcp"),
            ),
        ]);
        assert_eq!(
            evaluate(fields.clone()).expect("a complete endpoint projects its peer identity"),
            named_string("PeerId", "peer-a")
        );

        fields
            .remove(&KernelValue::String("transport".into()))
            .expect("the control removes only the transport field");
        assert_eq!(
            fields.get(&KernelValue::String("peer_id".into())),
            Some(&named_string("PeerId", "peer-a"))
        );
        let refusal = evaluate(fields)
            .expect_err("a readable peer_id does not make an incomplete endpoint valid");
        assert!(matches!(
            refusal,
            TransitionRefusal::EvaluationError { reason, .. }
                if reason == "mob_machine_member_peer_endpoint_peer_id expected MemberPeerEndpoint"
        ));
    }

    #[test]
    fn mob_host_peer_native_helper_rejects_peer_id_in_host_slot() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("host_peer_host_type_probe");
        let evaluate = |host| {
            kernel.eval_native_helper(
                "mob_machine_host_id_matches_peer_id",
                vec![host, named_string("PeerId", "same-id")],
                &transition,
            )
        };
        assert_eq!(
            evaluate(named_string("HostId", "same-id"))
                .expect("correct nominal types compare their equal text"),
            KernelValue::Bool(true)
        );
        assert_eq!(
            evaluate(named_string("HostId", "different-id"))
                .expect("correct nominal types also admit unequal text"),
            KernelValue::Bool(false)
        );
        let refusal = evaluate(named_string("PeerId", "same-id"))
            .expect_err("equal text does not make a PeerId a HostId");
        // Either declared-type validation or strict leaf extraction can enforce
        // this contract. The two independent refusal layers are both legitimate.
        assert!(matches!(
            refusal,
            TransitionRefusal::EvaluationError { reason, .. }
                if reason == "mob_machine_host_id_matches_peer_id expected HostId"
                    || reason == "mob_machine_host_id_matches_peer_id expected HostId text"
        ));
        // A correct outer tag must not hide a different nominal inner value.
        assert!(matches!(
            evaluate(KernelValue::Named {
                type_name: named_type_id("HostId"),
                value: Box::new(named_string("PeerId", "same-id")),
            }),
            Err(TransitionRefusal::EvaluationError { .. })
        ));
    }

    #[test]
    fn mob_host_peer_native_helper_rejects_host_id_in_peer_slot() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("host_peer_peer_type_probe");
        let evaluate = |peer| {
            kernel.eval_native_helper(
                "mob_machine_host_id_matches_peer_id",
                vec![named_string("HostId", "same-id"), peer],
                &transition,
            )
        };
        assert_eq!(
            evaluate(named_string("PeerId", "same-id"))
                .expect("correct nominal types compare their equal text"),
            KernelValue::Bool(true)
        );
        assert_eq!(
            evaluate(named_string("PeerId", "different-id"))
                .expect("correct nominal types also admit unequal text"),
            KernelValue::Bool(false)
        );
        let refusal = evaluate(named_string("HostId", "same-id"))
            .expect_err("equal text does not make a HostId a PeerId");
        assert!(matches!(
            refusal,
            TransitionRefusal::EvaluationError { reason, .. }
                if reason == "mob_machine_host_id_matches_peer_id expected PeerId"
                    || reason == "mob_machine_host_id_matches_peer_id expected PeerId text"
        ));
        // A correct outer tag must not hide a different nominal inner value.
        assert!(matches!(
            evaluate(KernelValue::Named {
                type_name: named_type_id("PeerId"),
                value: Box::new(named_string("HostId", "same-id")),
            }),
            Err(TransitionRefusal::EvaluationError { .. })
        ));
    }

    /// Every helper `KERNEL_NATIVE_HELPERS` lists has a dispatch arm that
    /// takes exactly the listed argument count, the table refuses any other
    /// count before the arm runs, and every helper
    /// `KERNEL_UNIMPLEMENTED_NATIVE_HELPERS` lists is refused as unknown.
    #[test]
    fn kernel_native_helper_table_matches_the_helper_arms() {
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let transition = transition_id("native_helper_table_probe");
        let mut listed = BTreeSet::new();
        for &(helper, arity) in KERNEL_NATIVE_HELPERS {
            assert!(listed.insert(helper), "`{helper}` is listed twice");
            match kernel.eval_native_helper(helper, vec![KernelValue::None; arity + 1], &transition)
            {
                Err(TransitionRefusal::EvaluationError { reason, .. }) => assert_eq!(
                    reason,
                    format!(
                        "native helper `{helper}` expects {arity} args, found {}",
                        arity + 1
                    )
                ),
                other => panic!(
                    "`{helper}` called with {} args must be refused by the table, got {other:?}",
                    arity + 1
                ),
            }
            // The listed count reaches the arm. Placeholder arguments may be
            // refused for their type ("expected ..."), never for their count
            // ("expects ...") and never as an unknown helper.
            if let Err(refusal) =
                kernel.eval_native_helper(helper, vec![KernelValue::None; arity], &transition)
            {
                let TransitionRefusal::EvaluationError { reason, .. } = &refusal else {
                    panic!("`{helper}` refused with a non-evaluation error: {refusal:?}");
                };
                assert!(
                    !reason.contains(" expects ") && !reason.starts_with("unknown helper"),
                    "`{helper}` takes {arity} args in KERNEL_NATIVE_HELPERS but its arm \
                     refuses that count: {reason}"
                );
            }
        }
        for &(helper, gap_reason) in KERNEL_UNIMPLEMENTED_NATIVE_HELPERS {
            assert!(
                !gap_reason.trim().is_empty(),
                "`{helper}` needs a written reason"
            );
            assert!(
                listed.insert(helper),
                "`{helper}` is both implemented and listed as a gap, or listed twice"
            );
            match kernel.eval_native_helper(helper, Vec::new(), &transition) {
                Err(TransitionRefusal::EvaluationError { reason, .. }) => {
                    assert_eq!(reason, format!("unknown helper `{helper}`"));
                }
                other => panic!("`{helper}` is listed as unimplemented, got {other:?}"),
            }
        }
    }

    #[allow(clippy::expect_used)]
    #[test]
    fn kernel_value_map_roundtrips_through_json() {
        let value = KernelValue::Map(BTreeMap::from([
            (
                KernelValue::String("members".into()),
                KernelValue::Set(BTreeSet::from([
                    KernelValue::String("agent.a".into()),
                    KernelValue::String("agent.b".into()),
                ])),
            ),
            (KernelValue::String("count".into()), KernelValue::U64(2)),
        ]));

        let encoded = serde_json::to_string(&value).expect("serialize kernel value");
        let decoded: KernelValue =
            serde_json::from_str(&encoded).expect("deserialize kernel value");

        assert_eq!(decoded, value);
    }
}

#[cfg(test)]
mod map_literal_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn runtime_delivery_kernel() -> GeneratedMachineKernel {
        let schema = meerkat_machine_schema::canonical_machine_schemas()
            .into_iter()
            .find(|machine| machine.machine.as_str() == "RuntimeDeliveryMachine")
            .expect("RuntimeDeliveryMachine schema");
        GeneratedMachineKernel::new(schema)
    }

    /// A populated map literal evaluates to exactly its entries (#1811).
    #[test]
    fn a_map_literal_evaluates_to_its_entries() {
        let kernel = runtime_delivery_kernel();
        let state = kernel.initial_state().expect("initial state");
        let transition = TransitionId::parse("ApplyNextDelivery").expect("transition id");
        let literal = Expr::MapLiteral(vec![
            (Expr::String("alpha".into()), Expr::U64(1)),
            (Expr::String("beta".into()), Expr::U64(2)),
        ]);
        let value = kernel
            .eval_expr(&state, &BTreeMap::new(), &literal, &transition)
            .expect("map literal evaluates");
        assert_eq!(
            value,
            KernelValue::Map(BTreeMap::from([
                (KernelValue::String("alpha".into()), KernelValue::U64(1)),
                (KernelValue::String("beta".into()), KernelValue::U64(2)),
            ]))
        );
    }

    /// A strict read of an absent key is an evaluation error, never a
    /// default (#1811).
    #[test]
    fn a_strict_read_of_an_absent_key_is_an_evaluation_error() {
        let kernel = runtime_delivery_kernel();
        let state = kernel.initial_state().expect("initial state");
        let transition = TransitionId::parse("ApplyNextDelivery").expect("transition id");
        let read = Expr::MapValue {
            map: Box::new(Expr::Field(
                meerkat_machine_schema::identity::FieldId::parse("delivery_sequences")
                    .expect("field id"),
            )),
            key: Box::new(Expr::String("absent".into())),
        };
        assert!(
            kernel
                .eval_expr(&state, &BTreeMap::new(), &read, &transition)
                .is_err()
        );
    }
}

#[cfg(test)]
mod option_order_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    /// Drive the interpreter's comparison expressions, using Rust's typed
    /// ordering as the oracle rather than the KernelValue representation.
    fn assert_order<T: Ord + std::fmt::Debug>(values: &[T], encode: impl Fn(&T) -> KernelValue) {
        let kernel = GeneratedMachineKernel::new(
            meerkat_machine_schema::catalog::dsl::dsl_runtime_delivery_machine(),
        );
        let state = kernel.initial_state().expect("initial state");
        let transition = TransitionId::parse("OptionOrderProbe").expect("transition id");
        for left in values {
            for right in values {
                let bindings = BTreeMap::from([
                    ("left".into(), encode(left)),
                    ("right".into(), encode(right)),
                ]);
                let a = Box::new(Expr::Binding("left".into()));
                let b = Box::new(Expr::Binding("right".into()));
                for (expr, expected) in [
                    (Expr::Lt(a.clone(), b.clone()), left < right),
                    (Expr::Lte(a.clone(), b.clone()), left <= right),
                    (Expr::Gt(a.clone(), b.clone()), left > right),
                    (Expr::Gte(a.clone(), b.clone()), left >= right),
                    (Expr::Eq(a.clone(), b.clone()), left == right),
                    (Expr::Neq(a, b), left != right),
                ] {
                    assert_eq!(
                        kernel
                            .eval_expr(&state, &bindings, &expr, &transition)
                            .expect("comparison evaluates"),
                        KernelValue::Bool(expected),
                        "{expr:?}: {left:?} versus {right:?}"
                    );
                }
            }
        }
    }

    fn optional_u64(value: &Option<u64>) -> KernelValue {
        value.map_or(KernelValue::None, |v| option_some(KernelValue::U64(v)))
    }

    #[test]
    fn option_comparisons_follow_rust_order_including_nested_options() {
        assert_order(&[None, Some(0), Some(1), Some(u64::MAX)], optional_u64);
        assert_order(&[None, Some(false), Some(true)], |v| {
            v.map_or(KernelValue::None, |v| option_some(KernelValue::Bool(v)))
        });
        assert_order(&[None, Some(""), Some("a"), Some("b")], |v| {
            v.map_or(KernelValue::None, |v| {
                option_some(KernelValue::String(v.into()))
            })
        });
        assert_order(&[None, Some(None), Some(Some(0)), Some(Some(1))], |v| {
            v.as_ref()
                .map_or(KernelValue::None, |v| option_some(optional_u64(v)))
        });
    }

    #[test]
    fn old_none_last_collection_json_keeps_its_values_when_read() {
        // The old derived order wrote Some(0) before None. Keep literal
        // old-order input: serializing with today's code would miss this.
        let some_zero = serde_json::json!({"type": "map", "entries": [[
            {"type": "string", "value": "value"},
            {"type": "u64", "value": 0}
        ]]});
        let none = serde_json::json!({"type": "none"});
        for (old_json, expected) in [
            (
                serde_json::json!({"type": "set", "items": [some_zero, none]}),
                KernelValue::Set(BTreeSet::from([
                    option_some(KernelValue::U64(0)),
                    KernelValue::None,
                ])),
            ),
            (
                serde_json::json!({"type": "map", "entries": [
                    [some_zero, {"type": "string", "value": "present"}],
                    [none, {"type": "string", "value": "absent"}]
                ]}),
                KernelValue::Map(BTreeMap::from([
                    (
                        option_some(KernelValue::U64(0)),
                        KernelValue::String("present".into()),
                    ),
                    (KernelValue::None, KernelValue::String("absent".into())),
                ])),
            ),
        ] {
            let decoded: KernelValue = serde_json::from_value(old_json.clone()).expect("old JSON");
            assert_eq!(
                decoded, expected,
                "membership and key/value associations survive"
            );
            let rewritten = serde_json::to_value(&decoded).expect("encode reordered collection");
            assert_ne!(
                rewritten, old_json,
                "iteration order intentionally changes bytes"
            );
            assert_eq!(
                serde_json::from_value::<KernelValue>(rewritten).expect("new JSON"),
                expected
            );
        }
    }
}
