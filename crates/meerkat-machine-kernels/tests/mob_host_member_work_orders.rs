//! Member work orders as a capability a member host declares: rows over the
//! catalog's MobMachine through the public kernel.
//!
//! The operator of a member host may declare that members placed on the host
//! act on work orders offered to them. The mob machine holds the declaration
//! per host with the host's other capabilities: it is recorded at the bind,
//! replaced by a rebind and by a refresh, restored by recovery and removed by
//! a revoke. A placed spawn that requires it is admitted only on a host that
//! declared it; a spawn that does not require it never reads it.
//!
//! The machine also holds which placed members were admitted with that
//! requirement: a member is in the set while its placement entry exists and
//! the placed spawn that wrote the entry required member work orders. A host
//! cannot drop its declaration while such a member is placed on it.
//!
//! Every payload is built from the schema: each member an input declares is
//! sent at the kernel's default for its type, with the row's own values on
//! top. The capability's own members are sent by name, so a row states what
//! it expects of them and nothing about the rest of the payload. Where the
//! rule is "the same arms as", the row reads the schema's arms. That also
//! holds the two triggers the public kernel cannot evaluate here (a host's
//! revoke and the recovery of a committed placed spawn call helpers it does
//! not have); their behaviour is in the typed rows of the mob crate.

#![cfg(feature = "test-oracle")]
#![allow(clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};

use meerkat_machine_kernels::test_oracle::{
    GeneratedMachineKernel, KernelEffect, KernelInput, KernelSignal, KernelState, KernelValue,
    TransitionOutcome, TransitionRefusal,
};
use meerkat_machine_schema::catalog::dsl::dsl_mob_machine;
use meerkat_machine_schema::identity::{
    EffectVariantId, EnumTypeId, EnumVariantId, FieldId, InputVariantId, NamedTypeId, PhaseId,
    SignalVariantId, TransitionId,
};
use meerkat_machine_schema::{MachineSchema, Update};

const HOST: &str = "host-b";
const HOST_ENDPOINT: &str = "tcp://hosts/host-b";
const MEMBER: &str = "worker";
const OWNER_BRIDGE: &str = "owner-bridge";
const PROFILE_DIGEST: &str = "profile-digest:worker:0";
const SPEC_DIGEST: &str = "resolved-spec-digest:worker:0";

/// The state member that holds each bound host's declaration.
const DECLARATIONS: &str = "host_member_work_orders";
/// The member a bind, a rebind, a refresh and a recovery carry it in.
const DECLARED: &str = "member_work_orders";
/// The member a spawn states its requirement in.
const REQUIRED: &str = "member_work_orders_required";
/// The arm that refuses a placed spawn for the missing declaration.
const DENIAL_ARM: &str = "BeginSpawnExecDeniedMissingCapabilityMemberWorkOrders";
/// What that arm emits.
const DENIAL_EFFECT: &str = "SpawnMemberWorkOrdersNotDeclared";
/// The state member that holds the placed members admitted with the
/// requirement.
const PLACED_MEMBERS: &str = "placed_members_with_work_orders";
/// A state member every bind, rebind, refresh, recovery and revoke of a host
/// already writes or removes with the host's other capabilities.
const EXISTING_CAPABILITY: &str = "host_tracked_input_cancel";
/// The state member that holds each placed member's host.
const PLACEMENTS: &str = "member_placement";

fn field(slug: &str) -> FieldId {
    FieldId::parse(slug).expect("valid field slug")
}

fn phase(slug: &str) -> PhaseId {
    PhaseId::parse(slug).expect("valid phase slug")
}

fn effect(slug: &str) -> EffectVariantId {
    EffectVariantId::parse(slug).expect("valid effect slug")
}

fn transition(slug: &str) -> TransitionId {
    TransitionId::parse(slug).expect("valid transition slug")
}

fn named_string(type_name: &str, value: &str) -> KernelValue {
    KernelValue::Named {
        type_name: NamedTypeId::parse(type_name).expect("valid named type slug"),
        value: Box::new(KernelValue::String(value.into())),
    }
}

fn named_u64(type_name: &str, value: u64) -> KernelValue {
    KernelValue::Named {
        type_name: NamedTypeId::parse(type_name).expect("valid named type slug"),
        value: Box::new(KernelValue::U64(value)),
    }
}

fn named_variant(enum_name: &str, variant: &str) -> KernelValue {
    KernelValue::NamedVariant {
        enum_name: EnumTypeId::parse(enum_name).expect("valid enum type slug"),
        variant: EnumVariantId::parse(variant).expect("valid enum variant slug"),
    }
}

fn some(value: KernelValue) -> KernelValue {
    KernelValue::Map(BTreeMap::from([(
        KernelValue::String("value".into()),
        value,
    )]))
}

fn text(value: &str) -> KernelValue {
    KernelValue::String(value.into())
}

fn host() -> KernelValue {
    named_string("HostId", HOST)
}

fn member() -> KernelValue {
    named_string("AgentIdentity", MEMBER)
}

/// The text a named or a plain string value holds.
fn text_of(value: &KernelValue) -> Option<&str> {
    match value {
        KernelValue::String(text) => Some(text),
        KernelValue::Named { value, .. } => text_of(value),
        _ => None,
    }
}

type Members = Vec<(&'static str, KernelValue)>;

/// The catalog's MobMachine and the public kernel over it.
struct Mob {
    schema: MachineSchema,
    kernel: GeneratedMachineKernel,
}

impl Mob {
    fn new() -> Self {
        let schema = dsl_mob_machine();
        Self {
            kernel: GeneratedMachineKernel::new(schema.clone()),
            schema,
        }
    }

    fn start(&self) -> KernelState {
        let state = self.kernel.initial_state().expect("initial state");
        assert_eq!(state.phase, phase("Running"));
        state
    }

    /// Every member the schema declares for the input, at the kernel's
    /// default, then `set` on top. A member in `set` is sent whether the
    /// schema declares it or not.
    fn input_payload(&self, name: &str, set: Members) -> KernelInput {
        let variant = self
            .schema
            .inputs
            .variant_named(name)
            .expect("the schema declares the input");
        let mut fields: BTreeMap<FieldId, KernelValue> = variant
            .fields
            .iter()
            .map(|declared| {
                (
                    declared.name.clone(),
                    self.kernel.default_value(&declared.ty),
                )
            })
            .collect();
        for (name, value) in set {
            fields.insert(field(name), value);
        }
        KernelInput {
            variant: InputVariantId::parse(name).expect("valid input variant slug"),
            fields,
        }
    }

    fn try_input(
        &self,
        state: &KernelState,
        name: &str,
        set: Members,
    ) -> Result<TransitionOutcome, TransitionRefusal> {
        self.kernel
            .transition(state, &self.input_payload(name, set))
    }

    fn input(&self, state: &KernelState, name: &str, set: Members) -> TransitionOutcome {
        self.try_input(state, name, set)
            .unwrap_or_else(|refusal| panic!("{name} must be taken: {refusal}"))
    }

    fn signal(&self, state: &KernelState, name: &str, set: Members) -> TransitionOutcome {
        let variant = self
            .schema
            .signals
            .variant_named(name)
            .expect("the schema declares the signal");
        let mut fields: BTreeMap<FieldId, KernelValue> = variant
            .fields
            .iter()
            .map(|declared| {
                (
                    declared.name.clone(),
                    self.kernel.default_value(&declared.ty),
                )
            })
            .collect();
        for (name, value) in set {
            fields.insert(field(name), value);
        }
        self.kernel
            .transition_signal(
                state,
                &KernelSignal {
                    variant: SignalVariantId::parse(name).expect("valid signal variant slug"),
                    fields,
                },
            )
            .unwrap_or_else(|refusal| panic!("{name} must be taken: {refusal}"))
    }

    /// A running mob with one bound host that declared `declared` at its bind.
    fn bound(&self, declared: bool) -> KernelState {
        let requested = self
            .input(
                &self.start(),
                "BeginHostBind",
                vec![
                    ("host_id", host()),
                    (
                        "expected_endpoint",
                        named_string("PeerAddress", HOST_ENDPOINT),
                    ),
                    ("binding_generation", KernelValue::U64(1)),
                ],
            )
            .next_state;
        let mut bind = host_facts(1, declared);
        bind.push(("endpoint", named_string("PeerAddress", HOST_ENDPOINT)));
        self.input(&requested, "CommitHostBind", bind).next_state
    }

    /// The owner bridge anchored and the member's profile authorized, with
    /// the resolved spec digest a placement needs when `resolved`.
    fn ready_to_place(
        &self,
        state: &KernelState,
        owner_bridge: bool,
        resolved: bool,
    ) -> KernelState {
        let state = if owner_bridge {
            self.input(
                state,
                "BindOwnerBridgeSession",
                vec![("bridge_session_id", named_string("SessionId", OWNER_BRIDGE))],
            )
            .next_state
        } else {
            state.clone()
        };
        self.input(
            &state,
            "AuthorizeSpawnProfile",
            vec![
                ("agent_identity", member()),
                ("profile_name", text("worker")),
                ("model", text("test-model")),
                ("profile_material_digest", text(PROFILE_DIGEST)),
                ("tool_config_digest", text("tool-config-digest")),
                ("skills_digest", text("skills-digest")),
                (
                    "resolved_spec_digest",
                    if resolved {
                        some(text(SPEC_DIGEST))
                    } else {
                        KernelValue::None
                    },
                ),
            ],
        )
        .next_state
    }
}

/// The capability record a bind, a rebind, a refresh and a recovery carry:
/// a host able to serve every kind of member, at `epoch`, declaring
/// `declared`.
fn host_facts(epoch: u64, declared: bool) -> Members {
    vec![
        ("host_id", host()),
        ("epoch", KernelValue::U64(epoch)),
        ("binding_generation", KernelValue::U64(1)),
        ("protocol_min", KernelValue::U64(4)),
        ("protocol_max", KernelValue::U64(4)),
        ("engine_version", text("engine-test")),
        ("durable_sessions", KernelValue::Bool(true)),
        ("autonomous_members", KernelValue::Bool(true)),
        ("hard_cancel_member", KernelValue::Bool(true)),
        ("tracked_input_cancel", KernelValue::Bool(true)),
        ("memory_store", KernelValue::Bool(true)),
        ("mcp", KernelValue::Bool(true)),
        (DECLARED, KernelValue::Bool(declared)),
    ]
}

/// A placed spawn of the member on the host, stating `required`.
fn placed_spawn(required: bool) -> Members {
    vec![
        ("agent_identity", member()),
        (
            "agent_runtime_id",
            named_string("AgentRuntimeId", "worker:0"),
        ),
        ("fence_token", named_u64("FenceToken", 1)),
        ("generation", named_u64("Generation", 0)),
        ("profile_material_digest", text(PROFILE_DIGEST)),
        (
            "runtime_mode",
            named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
        ),
        ("placement", some(host())),
        (
            "placed_spawn_id",
            some(named_string("PlacedSpawnId", "placed-spawn:worker:0")),
        ),
        (
            "placed_provision_operation_id",
            some(text("provision-operation:worker:0")),
        ),
        (
            "placed_operation_owner_session_id",
            some(named_string("SessionId", OWNER_BRIDGE)),
        ),
        (REQUIRED, KernelValue::Bool(required)),
    ]
}

/// What the machine holds for the host: `None` when it holds no declaration
/// for it, or no declarations at all.
fn declared(state: &KernelState) -> Option<bool> {
    let KernelValue::Map(hosts) = state.fields.get(&field(DECLARATIONS))? else {
        panic!("{DECLARATIONS} must be a map");
    };
    let (_, value) = hosts.iter().find(|(host, _)| text_of(host) == Some(HOST))?;
    match value {
        KernelValue::Bool(value) => Some(*value),
        other => panic!("a host's declaration must be a boolean, not {other:?}"),
    }
}

/// Whether the machine holds the member as admitted with the requirement:
/// `None` when the state has no such set.
fn admitted_with_requirement(state: &KernelState) -> Option<bool> {
    let KernelValue::Set(members) = state.fields.get(&field(PLACED_MEMBERS))? else {
        panic!("{PLACED_MEMBERS} must be a set");
    };
    Some(members.iter().any(|member| text_of(member) == Some(MEMBER)))
}

/// The host the machine holds as the member's placement.
fn placed_on(state: &KernelState) -> Option<&str> {
    let KernelValue::Map(placements) = state.fields.get(&field(PLACEMENTS))? else {
        panic!("{PLACEMENTS} must be a map");
    };
    placements
        .iter()
        .find(|(member, _)| text_of(member) == Some(MEMBER))
        .and_then(|(_, host)| text_of(host))
}

/// The arms whose updates insert into the state member, or with `insert`
/// false remove from it, at any depth of their updates.
fn arms_that_write(schema: &MachineSchema, member: &str, insert: bool) -> BTreeSet<String> {
    fn writes(updates: &[Update], member: &str, insert: bool) -> bool {
        updates.iter().any(|update| match update {
            Update::MapInsert { field, .. } | Update::SetInsert { field, .. } => {
                insert && field.as_str() == member
            }
            Update::MapRemove { field, .. } | Update::SetRemove { field, .. } => {
                !insert && field.as_str() == member
            }
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => writes(then_updates, member, insert) || writes(else_updates, member, insert),
            Update::ForEach { updates, .. } => writes(updates, member, insert),
            _ => false,
        })
    }
    schema
        .transitions
        .iter()
        .filter(|arm| writes(&arm.updates, member, insert))
        .map(|arm| arm.name.as_str().to_owned())
        .collect()
}

fn admission(outcome: &TransitionOutcome) -> Option<&KernelValue> {
    outcome
        .effects
        .iter()
        .find(|emitted| emitted.variant == effect("SpawnMemberAdmissionResolved"))
        .and_then(|emitted| emitted.fields.get(&field("admission")))
}

fn emitted<'a>(outcome: &'a TransitionOutcome, name: &str) -> Option<&'a KernelEffect> {
    outcome
        .effects
        .iter()
        .find(|emitted| emitted.variant == effect(name))
}

/// The refusal of a placed spawn for the missing declaration: its own arm,
/// its own effect naming the member and the host, and nothing changed.
fn assert_refused_for_the_declaration(before: &KernelState, outcome: &TransitionOutcome) {
    assert_eq!(
        outcome.transition,
        transition(DENIAL_ARM),
        "the spawn is refused by the arm for the missing declaration"
    );
    assert_eq!(
        &outcome.next_state, before,
        "a refused spawn changes nothing"
    );
    assert_eq!(
        outcome.effects.len(),
        1,
        "the refusal emits its own effect and nothing else: {:?}",
        outcome.effects
    );
    let refusal = emitted(outcome, DENIAL_EFFECT)
        .unwrap_or_else(|| panic!("the refusal emits {DENIAL_EFFECT}: {:?}", outcome.effects));
    assert_eq!(
        refusal
            .fields
            .get(&field("agent_identity"))
            .and_then(text_of),
        Some(MEMBER)
    );
    assert_eq!(
        refusal.fields.get(&field("host_id")).and_then(text_of),
        Some(HOST)
    );
}

#[test]
fn a_bind_records_what_the_host_declared() {
    let mob = Mob::new();
    for stated in [true, false] {
        let state = mob.bound(stated);
        assert_eq!(
            declared(&state),
            Some(stated),
            "the bind records the host's declaration ({stated})"
        );
    }
}

#[test]
fn a_refresh_and_a_rebind_replace_the_declaration() {
    let mob = Mob::new();
    let state = mob.bound(false);
    assert_eq!(declared(&state), Some(false));

    let refreshed = mob
        .input(&state, "RefreshHostCapabilities", host_facts(1, true))
        .next_state;
    assert_eq!(
        declared(&refreshed),
        Some(true),
        "a refresh that declares it is recorded"
    );

    let rebound = mob
        .input(&refreshed, "HostRebound", host_facts(2, false))
        .next_state;
    assert_eq!(
        declared(&rebound),
        Some(false),
        "a rebind that no longer declares it withdraws it"
    );

    let rebound_again = mob
        .input(&rebound, "HostRebound", host_facts(3, true))
        .next_state;
    assert_eq!(declared(&rebound_again), Some(true));

    let refreshed_again = mob
        .input(
            &rebound_again,
            "RefreshHostCapabilities",
            host_facts(3, false),
        )
        .next_state;
    assert_eq!(
        declared(&refreshed_again),
        Some(false),
        "a refresh that no longer declares it withdraws it"
    );
}

/// The declaration is one of a host's capabilities: the arms that record a
/// host's capability record record it, and the arms that remove the record
/// remove it. Read from the schema, so an arm added later is held to it too.
#[test]
fn the_declaration_is_written_and_removed_by_the_arms_that_write_and_remove_a_hosts_capabilities() {
    let schema = dsl_mob_machine();
    for insert in [true, false] {
        let capability_arms = arms_that_write(&schema, EXISTING_CAPABILITY, insert);
        assert!(
            !capability_arms.is_empty(),
            "the schema writes and removes {EXISTING_CAPABILITY}"
        );
        assert_eq!(
            arms_that_write(&schema, DECLARATIONS, insert),
            capability_arms,
            "{DECLARATIONS} is {} by the arms that do so for {EXISTING_CAPABILITY}",
            if insert { "written" } else { "removed" }
        );
    }
}

/// A member is forgotten wherever its placement is: every arm that removes a
/// placement entry removes the member from the set, and the set is written
/// only by the arms that write a placement entry.
#[test]
fn the_member_is_forgotten_by_every_arm_that_removes_its_placement() {
    let schema = dsl_mob_machine();
    let removes_placement = arms_that_write(&schema, PLACEMENTS, false);
    assert!(
        !removes_placement.is_empty(),
        "the schema removes placement entries"
    );
    let forgets_member = arms_that_write(&schema, PLACED_MEMBERS, false);
    let keeps_member: Vec<&String> = removes_placement.difference(&forgets_member).collect();
    assert!(
        keeps_member.is_empty(),
        "these arms remove a placement entry and keep the member in {PLACED_MEMBERS}: {keeps_member:?}"
    );
    assert_eq!(
        arms_that_write(&schema, PLACED_MEMBERS, true),
        arms_that_write(&schema, PLACEMENTS, true),
        "{PLACED_MEMBERS} is written by the arms that write a placement entry"
    );
}

#[test]
fn recovery_restores_the_declaration_of_a_bound_host() {
    let mob = Mob::new();
    for stated in [true, false] {
        let mut record = host_facts(1, stated);
        record.push(("endpoint", named_string("PeerAddress", HOST_ENDPOINT)));
        let recovered = mob.signal(&mob.start(), "RecoverHostBinding", record);
        assert_eq!(
            recovered.transition,
            transition("RecoverHostBindingRunning")
        );
        assert_eq!(
            declared(&recovered.next_state),
            Some(stated),
            "recovery restores the recorded declaration ({stated})"
        );
    }
}

#[test]
fn a_spawn_that_requires_member_work_orders_is_admitted_on_a_host_that_declared_them() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(true), true, true);
    assert_eq!(
        declared(&state),
        Some(true),
        "the host declared member work orders"
    );

    let opened = mob.input(&state, "BeginSpawnExec", placed_spawn(true));
    assert_eq!(opened.transition, transition("BeginSpawnExecRemote"));
    assert!(
        emitted(&opened, "RequestMemberMaterialization").is_some(),
        "the admitted placed spawn hands the materialization to the shell: {:?}",
        opened.effects
    );
    assert!(emitted(&opened, DENIAL_EFFECT).is_none());
}

#[test]
fn a_spawn_that_requires_member_work_orders_is_refused_on_a_host_that_did_not_declare_them() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(false), true, true);

    let refused = mob.input(&state, "BeginSpawnExec", placed_spawn(true));
    assert_refused_for_the_declaration(&state, &refused);
}

/// The refusal has one place in the ladder: after the host's other missing
/// capabilities and before the checks that follow them. Each case leaves a
/// later check failing too and must still meet exactly one arm.
#[test]
fn the_refusal_for_the_declaration_comes_before_the_checks_that_follow_it() {
    let mob = Mob::new();

    // No owner bridge anchored.
    let state = mob.ready_to_place(&mob.bound(false), false, true);
    let refused = mob.input(&state, "BeginSpawnExec", placed_spawn(true));
    assert_refused_for_the_declaration(&state, &refused);

    // No resolved spec digest authorized.
    let state = mob.ready_to_place(&mob.bound(false), true, false);
    let refused = mob.input(&state, "BeginSpawnExec", placed_spawn(true));
    assert_refused_for_the_declaration(&state, &refused);
}

/// A capability the ladder asks about earlier keeps its own refusal when the
/// declaration is missing as well.
#[test]
fn an_earlier_missing_capability_keeps_its_own_refusal() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(false), true, true);
    let mut facts = host_facts(1, false);
    facts.push(("mcp", KernelValue::Bool(false)));
    let no_mcp = mob
        .input(&state, "RefreshHostCapabilities", facts)
        .next_state;

    let mut spawn = placed_spawn(true);
    spawn.push(("mcp_required", KernelValue::Bool(true)));
    let refused = mob.input(&no_mcp, "BeginSpawnExec", spawn);
    assert_eq!(
        refused.transition,
        transition("BeginSpawnExecDeniedMissingCapabilityMcp")
    );
    assert_eq!(
        admission(&refused),
        Some(&named_variant(
            "MobSpawnMemberAdmissionKind",
            "MissingHostCapabilityMcp"
        ))
    );
    assert_eq!(refused.next_state, no_mcp);
}

/// A deployment that configures nothing: the host declares nothing, the spawn
/// requires nothing, and the placed spawn is admitted as before.
#[test]
fn a_spawn_that_requires_nothing_is_admitted_on_a_host_that_declared_nothing() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(false), true, true);

    let opened = mob.input(&state, "BeginSpawnExec", placed_spawn(false));
    assert_eq!(opened.transition, transition("BeginSpawnExecRemote"));
    assert!(emitted(&opened, "RequestMemberMaterialization").is_some());
}

/// WorkGraph item tools stay refused on a placement, whatever the host
/// declared about work orders.
#[test]
fn workgraph_item_tools_stay_refused_on_a_placement() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(true), true, true);

    let mut spawn = placed_spawn(true);
    spawn.push(("workgraph_required", KernelValue::Bool(true)));
    let refused = mob.input(&state, "BeginSpawnExec", spawn);
    assert_eq!(
        refused.transition,
        transition("BeginSpawnExecDeniedNonPortableWorkgraphTools")
    );
    assert_eq!(
        admission(&refused),
        Some(&named_variant(
            "MobSpawnMemberAdmissionKind",
            "NonPortableWorkgraphTools"
        ))
    );
    assert_eq!(refused.next_state, state);
}

#[test]
fn an_admitted_placed_spawn_records_whether_it_required_member_work_orders() {
    let mob = Mob::new();
    for required in [true, false] {
        let state = mob.ready_to_place(&mob.bound(true), true, true);
        assert_eq!(
            admitted_with_requirement(&state),
            Some(false),
            "no member is admitted yet"
        );

        let opened = mob.input(&state, "BeginSpawnExec", placed_spawn(required));
        assert_eq!(opened.transition, transition("BeginSpawnExecRemote"));
        assert_eq!(placed_on(&opened.next_state), Some(HOST));
        assert_eq!(
            admitted_with_requirement(&opened.next_state),
            Some(required),
            "the admitted placed spawn records its requirement ({required})"
        );
    }
}

/// A placed spawn that requires nothing ends what an earlier placement of
/// the same identity left. The earlier placement's two entries are written
/// directly: the row is about what the opener does with them.
#[test]
fn a_placed_spawn_that_requires_nothing_forgets_an_earlier_requirement() {
    let mob = Mob::new();
    let mut state = mob.ready_to_place(&mob.bound(true), true, true);
    assert_eq!(admitted_with_requirement(&state), Some(false));
    let Some(KernelValue::Set(members)) = state.fields.get_mut(&field(PLACED_MEMBERS)) else {
        panic!("{PLACED_MEMBERS} must be a set");
    };
    members.insert(member());
    let Some(KernelValue::Map(placements)) = state.fields.get_mut(&field(PLACEMENTS)) else {
        panic!("{PLACEMENTS} must be a map");
    };
    placements.insert(member(), host());
    assert_eq!(admitted_with_requirement(&state), Some(true));

    let opened = mob.input(&state, "BeginSpawnExec", placed_spawn(false));
    assert_eq!(opened.transition, transition("BeginSpawnExecRemote"));
    assert_eq!(placed_on(&opened.next_state), Some(HOST));
    assert_eq!(
        admitted_with_requirement(&opened.next_state),
        Some(false),
        "a placed spawn that requires nothing forgets the earlier requirement"
    );
}

/// A host cannot drop its declaration while a member admitted under it is
/// placed there: a refresh and a rebind that no longer declare it are
/// refused, and the same inputs that still declare it are taken.
#[test]
fn a_host_cannot_drop_its_declaration_while_a_member_admitted_under_it_is_placed_there() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(true), true, true);
    let placed = mob
        .input(&state, "BeginSpawnExec", placed_spawn(true))
        .next_state;

    for (input, epoch) in [("RefreshHostCapabilities", 1), ("HostRebound", 2)] {
        let dropped = mob.try_input(&placed, input, host_facts(epoch, false));
        assert!(
            matches!(dropped, Err(TransitionRefusal::NoMatchingTransition { .. })),
            "{input} that drops the declaration must be refused: {dropped:?}"
        );

        let kept = mob.input(&placed, input, host_facts(epoch, true));
        assert_eq!(declared(&kept.next_state), Some(true));
    }
}

/// A member placed on the host that required nothing does not hold the
/// host's declaration: the host may drop it.
#[test]
fn a_host_may_drop_its_declaration_when_no_member_admitted_under_it_is_placed_there() {
    let mob = Mob::new();
    let state = mob.ready_to_place(&mob.bound(true), true, true);
    let placed = mob
        .input(&state, "BeginSpawnExec", placed_spawn(false))
        .next_state;
    assert_eq!(placed_on(&placed), Some(HOST));
    assert_eq!(admitted_with_requirement(&placed), Some(false));

    for (input, epoch) in [("RefreshHostCapabilities", 1), ("HostRebound", 2)] {
        let dropped = mob.input(&placed, input, host_facts(epoch, false));
        assert_eq!(
            declared(&dropped.next_state),
            Some(false),
            "{input} that drops the declaration is taken"
        );
    }
}

/// A host's declaration is held by the members placed on THAT host. With the
/// member admitted with the requirement placed on a second bound host, the
/// first host's refresh and rebind without the declaration are taken and
/// leave the second host's declaration, and the second host's are refused.
#[test]
fn a_host_may_drop_its_declaration_while_the_member_admitted_under_it_is_placed_on_another_host() {
    const OTHER_HOST: &str = "host-c";
    const OTHER_HOST_ENDPOINT: &str = "tcp://hosts/host-c";
    let other_host = || named_string("HostId", OTHER_HOST);
    let other_host_facts = |epoch: u64, declared: bool| -> Members {
        host_facts(epoch, declared)
            .into_iter()
            .map(|(name, value)| {
                if name == "host_id" {
                    (name, other_host())
                } else {
                    (name, value)
                }
            })
            .collect()
    };
    let declared_by_other = |state: &KernelState| -> Option<bool> {
        let KernelValue::Map(hosts) = state.fields.get(&field(DECLARATIONS))? else {
            panic!("{DECLARATIONS} must be a map");
        };
        let (_, value) = hosts
            .iter()
            .find(|(host, _)| text_of(host) == Some(OTHER_HOST))?;
        match value {
            KernelValue::Bool(value) => Some(*value),
            other => panic!("a host's declaration must be a boolean, not {other:?}"),
        }
    };

    let mob = Mob::new();
    // Both hosts are bound and both declared.
    let requested = mob
        .input(
            &mob.bound(true),
            "BeginHostBind",
            vec![
                ("host_id", other_host()),
                (
                    "expected_endpoint",
                    named_string("PeerAddress", OTHER_HOST_ENDPOINT),
                ),
                ("binding_generation", KernelValue::U64(1)),
            ],
        )
        .next_state;
    let mut bind = other_host_facts(1, true);
    bind.push(("endpoint", named_string("PeerAddress", OTHER_HOST_ENDPOINT)));
    let both_bound = mob.input(&requested, "CommitHostBind", bind).next_state;
    assert_eq!(declared(&both_bound), Some(true));
    assert_eq!(declared_by_other(&both_bound), Some(true));

    // The member is admitted with the requirement on the OTHER host.
    let spawn: Members = placed_spawn(true)
        .into_iter()
        .map(|(name, value)| {
            if name == "placement" {
                (name, some(other_host()))
            } else {
                (name, value)
            }
        })
        .collect();
    let placed = mob
        .input(
            &mob.ready_to_place(&both_bound, true, true),
            "BeginSpawnExec",
            spawn,
        )
        .next_state;
    assert_eq!(placed_on(&placed), Some(OTHER_HOST));
    assert_eq!(admitted_with_requirement(&placed), Some(true));

    for (input, epoch) in [("RefreshHostCapabilities", 1), ("HostRebound", 2)] {
        let dropped = mob.input(&placed, input, host_facts(epoch, false));
        assert_eq!(
            declared(&dropped.next_state),
            Some(false),
            "{input} of the host that holds no such member is taken"
        );
        assert_eq!(
            declared_by_other(&dropped.next_state),
            Some(true),
            "{input} of one host leaves the other host's declaration"
        );

        let refused = mob.try_input(&placed, input, other_host_facts(epoch, false));
        assert!(
            matches!(refused, Err(TransitionRefusal::NoMatchingTransition { .. })),
            "{input} of the host that holds the member must be refused: {refused:?}"
        );
    }

    // A replacement bind of the host that holds no such member may drop the
    // declaration as well: the member admitted under one sits on the other
    // host, and the guard counts the members placed on the host it binds.
    let revoked = mob
        .input(
            &placed,
            "RevokeHost",
            vec![
                ("host_id", host()),
                ("binding_generation", KernelValue::U64(1)),
            ],
        )
        .next_state;
    let requested = mob
        .input(
            &revoked,
            "BeginHostBind",
            vec![
                ("host_id", host()),
                (
                    "expected_endpoint",
                    named_string("PeerAddress", HOST_ENDPOINT),
                ),
                ("binding_generation", KernelValue::U64(2)),
            ],
        )
        .next_state;
    let mut replacement: Members = host_facts(1, false)
        .into_iter()
        .map(|(name, value)| {
            if name == "binding_generation" {
                (name, KernelValue::U64(2))
            } else {
                (name, value)
            }
        })
        .collect();
    replacement.push(("endpoint", named_string("PeerAddress", HOST_ENDPOINT)));
    let rebound = mob.input(&requested, "CommitHostBind", replacement);
    assert_eq!(
        declared(&rebound.next_state),
        Some(false),
        "a replacement bind of the host that holds no such member is taken"
    );
    assert_eq!(
        declared_by_other(&rebound.next_state),
        Some(true),
        "a replacement bind of one host leaves the other host's declaration"
    );
    assert_eq!(placed_on(&rebound.next_state), Some(OTHER_HOST));
    assert_eq!(admitted_with_requirement(&rebound.next_state), Some(true));
}

/// A replacement bind must keep the declaration. The host is revoked while
/// the member admitted with the requirement stays placed on it; a bind at
/// the next generation that no longer declares member work orders is
/// refused, and the same bind that declares them is taken.
#[test]
fn a_replacement_bind_cannot_drop_the_declaration_a_placed_member_was_admitted_under() {
    let mob = Mob::new();
    let placed = mob
        .input(
            &mob.ready_to_place(&mob.bound(true), true, true),
            "BeginSpawnExec",
            placed_spawn(true),
        )
        .next_state;
    let revoked = mob
        .input(
            &placed,
            "RevokeHost",
            vec![
                ("host_id", host()),
                ("binding_generation", KernelValue::U64(1)),
            ],
        )
        .next_state;
    assert_eq!(
        placed_on(&revoked),
        Some(HOST),
        "a revoke keeps the member's placement"
    );
    assert_eq!(admitted_with_requirement(&revoked), Some(true));
    assert_eq!(
        declared(&revoked),
        None,
        "a revoke removes the host's declaration"
    );

    let requested = mob
        .input(
            &revoked,
            "BeginHostBind",
            vec![
                ("host_id", host()),
                (
                    "expected_endpoint",
                    named_string("PeerAddress", HOST_ENDPOINT),
                ),
                ("binding_generation", KernelValue::U64(2)),
            ],
        )
        .next_state;
    let replacement = |declared: bool| -> Members {
        let mut bind: Members = host_facts(1, declared)
            .into_iter()
            .map(|(name, value)| {
                if name == "binding_generation" {
                    (name, KernelValue::U64(2))
                } else {
                    (name, value)
                }
            })
            .collect();
        bind.push(("endpoint", named_string("PeerAddress", HOST_ENDPOINT)));
        bind
    };

    let dropped = mob.try_input(&requested, "CommitHostBind", replacement(false));
    assert!(
        matches!(dropped, Err(TransitionRefusal::NoMatchingTransition { .. })),
        "a replacement bind that drops the declaration must be refused: {dropped:?}"
    );
    let kept = mob.input(&requested, "CommitHostBind", replacement(true));
    assert_eq!(declared(&kept.next_state), Some(true));
}
