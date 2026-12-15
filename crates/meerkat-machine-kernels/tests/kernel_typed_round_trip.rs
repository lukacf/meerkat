//! Kernel runtime typed round-trip tests (Wave-b B-3).
//!
//! Exercises the retyped [`KernelState`], [`KernelInput`], [`KernelSignal`],
//! [`KernelEffect`], [`TransitionOutcome`], and [`TransitionRefusal`] surface
//! against real catalog machines. Every assertion is against a typed identity
//! newtype (`PhaseId`, `InputVariantId`, `SignalVariantId`, `EffectVariantId`,
//! `FieldId`, `TransitionId`, `EnumTypeId`, `EnumVariantId`) — no bare strings.

#![cfg(feature = "test-oracle")]
#![allow(clippy::expect_used, clippy::panic, clippy::redundant_clone)]

use std::collections::BTreeMap;

use meerkat_machine_kernels::test_oracle::{
    GeneratedMachineKernel, KernelEffect, KernelInput, KernelSignal, KernelState, KernelValue,
    TransitionOutcome, TransitionRefusal,
};
use meerkat_machine_schema::RouteVariantId;
use meerkat_machine_schema::catalog::dsl::{
    dsl_meerkat_machine as meerkat_machine, dsl_mob_machine as mob_machine,
};
use meerkat_machine_schema::identity::{
    EffectVariantId, EnumTypeId, EnumVariantId, FieldId, InputVariantId, MachineId, NamedTypeId,
    PhaseId, SignalVariantId, TransitionId,
};

fn input(slug: &str) -> InputVariantId {
    InputVariantId::parse(slug).expect("valid input variant slug")
}

fn signal(slug: &str) -> SignalVariantId {
    SignalVariantId::parse(slug).expect("valid signal variant slug")
}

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

fn enum_type(slug: &str) -> EnumTypeId {
    EnumTypeId::parse(slug).expect("valid enum type slug")
}

fn enum_variant(slug: &str) -> EnumVariantId {
    EnumVariantId::parse(slug).expect("valid enum variant slug")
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
        enum_name: enum_type(enum_name),
        variant: enum_variant(variant),
    }
}

fn option_some(value: KernelValue) -> KernelValue {
    KernelValue::Map(BTreeMap::from([(
        KernelValue::String("value".into()),
        value,
    )]))
}

fn revoke_host_fixture(
    kernel: &GeneratedMachineKernel,
    phase_name: &str,
    host: &KernelValue,
) -> KernelState {
    let mut state = kernel.initial_state().expect("initial Mob state");
    state.phase = phase(phase_name);
    state
        .fields
        .insert(field("member_run_starts_held"), KernelValue::Bool(true));
    state
        .fields
        .insert(field("destroy_admitted"), KernelValue::Bool(true));
    state.fields.insert(
        field("host_bind_phase"),
        KernelValue::Map(BTreeMap::from([(
            host.clone(),
            named_variant("HostBindPhase", "Requested"),
        )])),
    );
    for name in [
        "host_binding_generations",
        "host_binding_generation_highwater",
    ] {
        state.fields.insert(
            field(name),
            KernelValue::Map(BTreeMap::from([(host.clone(), KernelValue::U64(7))])),
        );
    }
    state
}

fn revoke_host_input(host: KernelValue) -> KernelInput {
    KernelInput {
        variant: input("RevokeHost"),
        fields: BTreeMap::from([
            (field("host_id"), host),
            (field("binding_generation"), KernelValue::U64(7)),
        ]),
    }
}

fn placed_kickoff_for_host(host: KernelValue) -> KernelValue {
    KernelValue::Named {
        type_name: NamedTypeId::parse("PlacedKickoffObligation").expect("named type"),
        value: Box::new(KernelValue::Map(BTreeMap::from([
            (
                KernelValue::String("agent_identity".into()),
                named_string("AgentIdentity", "member"),
            ),
            (KernelValue::String("host_id".into()), host),
            // Deliberately differs from the revoked generation: custody is
            // fenced by host identity, not by a generation equality check.
            (
                KernelValue::String("host_binding_generation".into()),
                named_u64("HostBindingGeneration", 99),
            ),
            (
                KernelValue::String("member_session_id".into()),
                named_string("SessionId", "session"),
            ),
            (
                KernelValue::String("generation".into()),
                named_u64("Generation", 2),
            ),
            (
                KernelValue::String("fence_token".into()),
                named_u64("FenceToken", 3),
            ),
            (
                KernelValue::String("input_id".into()),
                named_string("InputId", "input"),
            ),
            (
                KernelValue::String("objective_id".into()),
                KernelValue::String("objective".into()),
            ),
        ]))),
    }
}

/// Exercise the public interpreter against the production mutator, including
/// the tombstone update after the formerly unimplemented custody guard.
#[test]
fn mob_revoke_host_matches_production_in_each_admitted_phase() {
    use meerkat_machine_schema::catalog::dsl::mob_machine::{
        HostBindPhase, HostBindingGenerationTombstone, HostId, MobMachineAuthority,
        MobMachineEffect, MobMachineInput, MobMachineMutator, MobMachineTransitionError, MobPhase,
    };

    let kernel = GeneratedMachineKernel::new(mob_machine());
    for (phase_name, native_phase, arm) in [
        ("Running", MobPhase::Running, "RevokeHost"),
        ("Stopped", MobPhase::Stopped, "RevokeHostNotRunningStopped"),
        (
            "Completed",
            MobPhase::Completed,
            "RevokeHostNotRunningCompleted",
        ),
    ] {
        for destroy_admitted in [false, true] {
            let host = HostId::from("host");
            let mut typed = MobMachineAuthority::new().state().clone();
            typed.lifecycle_phase = native_phase;
            typed.member_run_starts_held = true;
            typed.destroy_admitted = destroy_admitted;
            typed
                .host_bind_phase
                .insert(host.clone(), HostBindPhase::Requested);
            typed.host_binding_generations.insert(host.clone(), 7);
            typed
                .host_binding_generation_highwater
                .insert(host.clone(), 7);
            let mut authority = MobMachineAuthority::recover_from_state(typed.clone())
                .expect("a tracked bind request is a valid recovered state");
            let host_value = named_string("HostId", "host");
            let mut state = revoke_host_fixture(&kernel, phase_name, &host_value);
            state.fields.insert(
                field("destroy_admitted"),
                KernelValue::Bool(destroy_admitted),
            );
            let actual = authority.apply(MobMachineInput::RevokeHost {
                host_id: host.clone(),
                binding_generation: 7,
            });
            let interpreted = kernel.transition(&state, &revoke_host_input(host_value.clone()));
            if phase_name == "Completed" && !destroy_admitted {
                assert!(
                    matches!(actual, Err(MobMachineTransitionError::GuardRejected { .. })),
                    "completed revoke requires an admitted destroy"
                );
                assert!(matches!(
                    interpreted,
                    Err(TransitionRefusal::NoMatchingTransition { .. })
                ));
                assert_eq!(authority.state(), &typed);
                continue;
            }
            let actual = actual.expect("production revoke is admitted");
            let interpreted = interpreted.expect("public oracle evaluates the same revoke");
            assert_eq!(interpreted.transition, transition(arm));
            assert_eq!(
                actual.effects(),
                &[MobMachineEffect::HostRevoked {
                    host_id: host.clone(),
                    binding_generation: 7,
                }]
            );
            assert_eq!(
                interpreted.effects,
                vec![KernelEffect {
                    variant: effect("HostRevoked"),
                    fields: BTreeMap::from([
                        (field("host_id"), host_value.clone()),
                        (field("binding_generation"), KernelValue::U64(7)),
                    ]),
                }]
            );
            typed.host_bind_phase.remove(&host);
            typed.host_binding_generations.remove(&host);
            typed
                .confirmed_host_binding_revocations
                .insert(HostBindingGenerationTombstone {
                    host_id: host,
                    binding_generation: 7,
                });
            assert_eq!(authority.state(), &typed, "only the revoke's fields change");
            for name in ["host_bind_phase", "host_binding_generations"] {
                state
                    .fields
                    .insert(field(name), KernelValue::Map(BTreeMap::new()));
            }
            state.fields.insert(
                field("confirmed_host_binding_revocations"),
                KernelValue::Set(std::collections::BTreeSet::from([KernelValue::Named {
                    type_name: NamedTypeId::parse("HostBindingGenerationTombstone")
                        .expect("named type"),
                    value: Box::new(KernelValue::Map(BTreeMap::from([
                        (KernelValue::String("host_id".into()), host_value),
                        (
                            KernelValue::String("binding_generation".into()),
                            KernelValue::U64(7),
                        ),
                    ]))),
                }])),
            );
            assert_eq!(
                interpreted.next_state, state,
                "the oracle preserves every other field"
            );
        }
    }
}

/// Guard-level fixtures, not a claim that these synthetic member records are
/// reachable lifecycle states. The production predicate asks only whether
/// either custody set holds an obligation for this host.
#[test]
fn mob_revoke_host_checks_both_kickoff_custody_sets_by_host_only() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    for phase_name in ["Running", "Stopped", "Completed"] {
        for named_target in [false, true] {
            let host = if named_target {
                named_string("HostId", "host")
            } else {
                KernelValue::String("host".into())
            };
            for named_row in [false, true] {
                for (pending, resolved, allowed) in [
                    (None, None, true),
                    (Some("host"), None, false),
                    (None, Some("host"), false),
                    (Some("other"), Some("elsewhere"), true),
                    (Some("other"), Some("host"), false),
                ] {
                    let mut state = revoke_host_fixture(&kernel, phase_name, &host);
                    for (field_name, row_host) in [
                        ("pending_placed_kickoff_outcomes", pending),
                        ("resolved_placed_kickoff_outcomes", resolved),
                    ] {
                        let rows = row_host.map(|name| {
                            placed_kickoff_for_host(if named_row {
                                named_string("HostId", name)
                            } else {
                                KernelValue::String(name.into())
                            })
                        });
                        state.fields.insert(
                            field(field_name),
                            KernelValue::Set(rows.into_iter().collect()),
                        );
                    }
                    let result = kernel.transition(&state, &revoke_host_input(host.clone()));
                    if allowed {
                        let result = result.expect("only another host holds custody");
                        for name in [
                            "pending_placed_kickoff_outcomes",
                            "resolved_placed_kickoff_outcomes",
                        ] {
                            assert_eq!(
                                result.next_state.fields[&field(name)],
                                state.fields[&field(name)]
                            );
                        }
                    } else {
                        assert!(
                            matches!(result, Err(TransitionRefusal::NoMatchingTransition { .. })),
                            "same-host custody must refuse {phase_name}: {result:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn mob_revoke_host_refuses_malformed_kickoff_host_values() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let host = named_string("HostId", "host");
    for invalid_host in [named_string("AgentIdentity", "other"), KernelValue::U64(7)] {
        let mut state = revoke_host_fixture(&kernel, "Running", &host);
        state.fields.insert(
            field("pending_placed_kickoff_outcomes"),
            KernelValue::Set(std::collections::BTreeSet::from([placed_kickoff_for_host(
                invalid_host,
            )])),
        );
        let result = kernel.transition(&state, &revoke_host_input(host.clone()));
        let Err(TransitionRefusal::EvaluationError { reason, .. }) = result else {
            panic!("a malformed custody host must be refused: {result:?}");
        };
        assert!(
            !reason.starts_with("unknown helper"),
            "not the old missing-helper refusal"
        );
        // State validation may refuse a malformed record before the helper;
        // either path must refuse it rather than treating it as another host.
        assert!(
            reason.contains("HostId") || reason.contains("declared type"),
            "{reason}"
        );
    }
}

/// Guard-level dispatch matrix, including the syntactic Destroyed arms.
/// The mapped Destroyed fixtures are deliberately stronger than reachability:
/// ordinary destruction clears the identity. TLC separately witnesses the
/// overlap through real transitions in Running, Stopped and Completed.
#[test]
fn mob_router_member_removal_has_one_arm_in_each_phase() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let mut failures = Vec::new();
    let mut checked = 0;
    for phase_name in ["Running", "Stopped", "Completed", "Destroyed"] {
        for (present, bound, live, expected_arm) in [
            (false, false, false, Some("Missing")),
            (true, false, true, Some("Unbound")),
            (true, true, true, None),
            (true, false, false, Some("Unbound")),
            (true, true, false, Some("RuntimeNotLive")),
        ] {
            checked += 1;
            let identity = named_string("AgentIdentity", "member");
            let runtime = named_string("AgentRuntimeId", "runtime");
            let mut state = kernel.initial_state().expect("initial Mob state");
            state.phase = phase(phase_name);
            if present {
                state.fields.insert(
                    field("identity_to_runtime"),
                    KernelValue::Map(BTreeMap::from([(identity.clone(), runtime.clone())])),
                );
            }
            if bound {
                state.fields.insert(
                    field("member_session_bindings"),
                    KernelValue::Map(BTreeMap::from([(
                        identity.clone(),
                        named_string("SessionId", "session"),
                    )])),
                );
            }
            if live {
                state.fields.insert(
                    field("live_runtime_ids"),
                    KernelValue::Set(std::collections::BTreeSet::from([runtime])),
                );
            }
            let result = kernel.transition(
                &state,
                &KernelInput {
                    variant: input("AuthorizeMobEventRouterMemberRemoval"),
                    fields: BTreeMap::from([(field("agent_identity"), identity.clone())]),
                },
            );
            match (expected_arm, result) {
                (Some(arm), Ok(result)) => {
                    assert_eq!(result.transition, transition(&format!("AuthorizeMobEventRouterMemberRemoval{arm}{phase_name}")));
                    assert_eq!(result.next_state, state, "authorization changes no field");
                    assert_eq!(result.effects, vec![KernelEffect {
                        variant: effect("AuthorizeMobEventRouterMemberRemoval"),
                        fields: BTreeMap::from([(field("agent_identity"), identity)]),
                    }]);
                }
                (None, Err(TransitionRefusal::NoMatchingTransition { .. })) => {}
                (expected, actual) => failures.push(format!("phase={phase_name} present={present} bound={bound} live={live}, expected {expected:?}, got {actual:?}")),
            }
        }
    }
    assert_eq!(checked, 20);
    assert!(
        failures.is_empty(),
        "removal authorization must have one arm or refuse a live bound member:\n{}",
        failures.join("\n")
    );
}

/// A reachable native-dispatch witness for the two formerly agreeing arms.
/// Keep this path in the suite that enables debug exclusivity assertions.
#[test]
fn mob_unbound_destroyed_runtime_removal_preserves_state_and_authorizes_once() {
    use meerkat_machine_schema::catalog::dsl::mob_machine::{
        AgentIdentity, AgentRuntimeId, FenceToken, Generation, MobMachineAuthority,
        MobMachineEffect, MobMachineInput, MobMachineMutator, MobMachineSignal,
        SpawnPolicyRuntimeMode,
    };

    let identity = AgentIdentity::from("member");
    let runtime = AgentRuntimeId::from("runtime");
    let mut authority = MobMachineAuthority::new();
    authority
        .apply_signal(MobMachineSignal::RecoverRosterMember {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime.clone(),
            fence_token: FenceToken(1),
            generation: Generation(1),
            profile_name: "worker".into(),
            runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
            external_addressable: false,
        })
        .expect("recover unbound member");
    authority
        .apply_signal(MobMachineSignal::ObserveRuntimeDestroyed {
            agent_runtime_id: runtime,
            fence_token: FenceToken(1),
        })
        .expect("observe the recovered runtime ending");
    let before = authority.state().clone();
    let removal = authority
        .apply(MobMachineInput::AuthorizeMobEventRouterMemberRemoval {
            agent_identity: identity.clone(),
        })
        .expect("authorize removal of the unbound, nonlive member");
    assert_eq!(authority.state(), &before);
    assert!(matches!(
        removal.effects(),
        [MobMachineEffect::AuthorizeMobEventRouterMemberRemoval { agent_identity }]
            if agent_identity == &identity
    ));
}

/// TLC found that a duplicate delta on a discarded response enabled both
/// InvalidOrDuplicate and Discarded. Check the entire finite classifier,
/// including parity with the production mutator's existing first-arm priority.
#[test]
fn realtime_assistant_delta_has_one_arm_and_preserves_duplicate_priority() {
    use meerkat_machine_schema::catalog::dsl::dsl_session_document_machine;
    use meerkat_machine_schema::catalog::dsl::session_document::{
        RealtimeTranscriptLaneKind as Lane, SessionDocumentEffect as Effect,
        SessionDocumentInput as Input, SessionDocumentMachineAuthority as Authority,
        SessionDocumentMachineMutator as Mutator,
    };

    use meerkat_core::session_document::{
        RealtimeTranscriptLaneKind as CoreLane, SessionDocumentEffect as CoreEffect,
        SessionDocumentMachineAuthority as CoreAuthority,
    };

    let kernel = GeneratedMachineKernel::new(dsl_session_document_machine());
    let state = kernel
        .initial_state()
        .expect("session document initial state");
    let lanes = [
        ("Display", Lane::Display, CoreLane::Display),
        ("Spoken", Lane::Spoken, CoreLane::Spoken),
        (
            "SpokenUnmeasured",
            Lane::SpokenUnmeasured,
            CoreLane::SpokenUnmeasured,
        ),
    ];
    for mask in 0_u8..128 {
        let bit = |index: u8| mask & (1_u8 << index) != 0;
        let valid = bit(0);
        let discarded = bit(1);
        let present = bit(2);
        let seen = bit(3);
        let has_text = bit(4);
        let completed = bit(5);
        let after_write = bit(6);
        for (current_name, current_lane, core_current_lane) in lanes {
            for (requested_name, requested_lane, core_requested_lane) in lanes {
                let expected = if !valid || (present && seen) {
                    "ResolveRealtimeAssistantDeltaInvalidOrDuplicate"
                } else if discarded {
                    "ResolveRealtimeAssistantDeltaDiscarded"
                } else if has_text && current_lane != requested_lane {
                    "ResolveRealtimeAssistantDeltaLaneConflict"
                } else {
                    "ResolveRealtimeAssistantDeltaAccepted"
                };
                let result = kernel
                    .transition(
                        &state,
                        &KernelInput {
                            variant: input("ResolveRealtimeAssistantDelta"),
                            fields: BTreeMap::from([
                                (field("response_id_valid"), KernelValue::Bool(valid)),
                                (field("response_discarded"), KernelValue::Bool(discarded)),
                                (field("delta_id_present"), KernelValue::Bool(present)),
                                (field("delta_id_seen"), KernelValue::Bool(seen)),
                                (field("item_has_text"), KernelValue::Bool(has_text)),
                                (field("response_completed"), KernelValue::Bool(completed)),
                                (
                                    field("text_after_write_present"),
                                    KernelValue::Bool(after_write),
                                ),
                                (
                                    field("current_lane"),
                                    named_variant("RealtimeTranscriptLaneKind", current_name),
                                ),
                                (
                                    field("requested_lane"),
                                    named_variant("RealtimeTranscriptLaneKind", requested_name),
                                ),
                            ]),
                        },
                    )
                    .expect("every delta must enable exactly one arm");
                assert_eq!(
                    result.transition,
                    transition(expected),
                    "mask {mask}, lanes {current_name}/{requested_name}"
                );

                let mut authority = Authority::new();
                let actual = Mutator::apply(
                    &mut authority,
                    Input::ResolveRealtimeAssistantDelta {
                        response_id_valid: valid,
                        response_discarded: discarded,
                        delta_id_present: present,
                        delta_id_seen: seen,
                        item_has_text: has_text,
                        current_lane,
                        requested_lane,
                        response_completed: completed,
                        text_after_write_present: after_write,
                    },
                )
                .expect("production classifier accepts every delta");
                let [
                    Effect::RealtimeTranscriptEventResolved {
                        observe_item,
                        observe_skipped,
                        append_assistant_segment,
                        materialize_ready_items,
                        ..
                    },
                ] = actual.effects()
                else {
                    panic!("one transcript resolution effect")
                };
                // The generated Core protocol rejects multiple matching arms;
                // unlike the DSL mutator, it never resolves one by order.
                let core_effects = CoreAuthority::new()
                    .resolve_realtime_assistant_delta(
                        valid,
                        discarded,
                        present,
                        seen,
                        has_text,
                        core_current_lane,
                        core_requested_lane,
                        completed,
                        after_write,
                    )
                    .expect("Core protocol must accept exactly one delta classification");
                let [
                    CoreEffect::RealtimeTranscriptEventResolved {
                        observe_item: core_observe_item,
                        observe_skipped: core_observe_skipped,
                        append_assistant_segment: core_append,
                        materialize_ready_items: core_materialize,
                        ..
                    },
                ] = core_effects.as_slice()
                else {
                    panic!("one Core transcript resolution effect")
                };
                assert_eq!(
                    (
                        *core_observe_item,
                        *core_observe_skipped,
                        *core_append,
                        *core_materialize
                    ),
                    (
                        *observe_item,
                        *observe_skipped,
                        *append_assistant_segment,
                        *materialize_ready_items
                    )
                );
                let invalid = !valid || (present && seen);
                assert_eq!(*observe_item, !invalid && !discarded);
                assert_eq!(*observe_skipped, !invalid && discarded);
                assert_eq!(
                    *append_assistant_segment,
                    expected == "ResolveRealtimeAssistantDeltaAccepted"
                );
                assert_eq!(*materialize_ready_items, !invalid);
            }
        }
    }
}

/// A stale expected session must not compete with an earlier refusal. TLC
/// found all three overlaps after roster recovery: external addressability,
/// peer-only internal delivery, and retirement. Reach those states through
/// ordinary signals, then compare the exhaustive kernel with the mutator's
/// existing refusal priority, including requests that need no refusal.
#[test]
fn mob_submit_rejection_has_one_arm_and_preserves_refusal_priority() {
    use meerkat_machine_schema::catalog::dsl::mob_machine::{
        AgentIdentity, AgentRuntimeId, FenceToken, Generation, MobMachineAuthority,
        MobMachineEffect, MobMachineInput, MobMachineMutator, MobMachineSignal, SessionId,
        SpawnPolicyRuntimeMode, SubmitWorkRejectReasonKind as Reason, WorkOrigin,
    };

    let kernel = GeneratedMachineKernel::new(mob_machine());
    let mut ambiguities = Vec::new();
    let mut checked = 0;
    for externally_addressable in [false, true] {
        // Peer-only and session-bound members, both live and retiring, are
        // reachable through ordinary recovery and retirement signals.
        for (bound, retiring) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut authority = MobMachineAuthority::new();
            let mut state = kernel.initial_state().expect("initial Mob state");
            let mut advance = |name: &str, fields, actual_signal| {
                state = kernel
                    .transition_signal(
                        &state,
                        &KernelSignal {
                            variant: signal(name),
                            fields,
                        },
                    )
                    .expect("the recovery/retirement signal has one arm")
                    .next_state;
                authority
                    .apply_signal(actual_signal)
                    .expect("mutator reaches the same state");
            };
            advance(
                "RecoverRosterMember",
                BTreeMap::from([
                    (
                        field("agent_identity"),
                        named_string("AgentIdentity", "member"),
                    ),
                    (
                        field("agent_runtime_id"),
                        named_string("AgentRuntimeId", "runtime"),
                    ),
                    (field("fence_token"), named_u64("FenceToken", 1)),
                    (field("generation"), named_u64("Generation", 1)),
                    (field("profile_name"), KernelValue::String("worker".into())),
                    (
                        field("runtime_mode"),
                        named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
                    ),
                    (
                        field("external_addressable"),
                        KernelValue::Bool(externally_addressable),
                    ),
                ]),
                MobMachineSignal::RecoverRosterMember {
                    agent_identity: AgentIdentity::from("member"),
                    agent_runtime_id: AgentRuntimeId::from("runtime"),
                    fence_token: FenceToken(1),
                    generation: Generation(1),
                    profile_name: "worker".into(),
                    runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                    external_addressable: externally_addressable,
                },
            );
            if bound {
                advance(
                    "RecoverMemberSessionBinding",
                    BTreeMap::from([
                        (
                            field("agent_identity"),
                            named_string("AgentIdentity", "member"),
                        ),
                        (
                            field("agent_runtime_id"),
                            named_string("AgentRuntimeId", "runtime"),
                        ),
                        (
                            field("bridge_session_id"),
                            named_string("SessionId", "current"),
                        ),
                        (field("replacing"), KernelValue::None),
                    ]),
                    MobMachineSignal::RecoverMemberSessionBinding {
                        agent_identity: AgentIdentity::from("member"),
                        agent_runtime_id: AgentRuntimeId::from("runtime"),
                        bridge_session_id: SessionId::from("current"),
                        replacing: None,
                    },
                );
            }
            if retiring {
                advance(
                    "RetireMember",
                    BTreeMap::from([
                        (
                            field("agent_identity"),
                            named_string("AgentIdentity", "member"),
                        ),
                        (
                            field("agent_runtime_id"),
                            named_string("AgentRuntimeId", "runtime"),
                        ),
                        (field("fence_token"), named_u64("FenceToken", 1)),
                        (
                            field("session_id"),
                            if bound {
                                option_some(named_string("SessionId", "current"))
                            } else {
                                KernelValue::None
                            },
                        ),
                    ]),
                    MobMachineSignal::RetireMember {
                        agent_identity: AgentIdentity::from("member"),
                        agent_runtime_id: AgentRuntimeId::from("runtime"),
                        fence_token: FenceToken(1),
                        session_id: bound.then(|| SessionId::from("current")),
                    },
                );
            }
            for (origin_name, origin) in [
                ("External", WorkOrigin::External),
                ("Internal", WorkOrigin::Internal),
                ("Ingest", WorkOrigin::Ingest),
            ] {
                for expected_session in [None, Some("current"), Some("stale")] {
                    for fence in [1, 2] {
                        checked += 1;
                        let expected = if fence != 1 {
                            Some(Reason::StaleFenceToken)
                        } else if retiring {
                            Some(Reason::MemberNotFound)
                        } else if (origin == WorkOrigin::External && !externally_addressable)
                            || (origin == WorkOrigin::Internal && !bound)
                        {
                            Some(Reason::NotExternallyAddressable)
                        } else if expected_session.is_some()
                            && expected_session != bound.then_some("current")
                        {
                            Some(Reason::StaleSessionBinding)
                        } else {
                            None
                        };
                        let result = kernel.transition(
                            &state,
                            &KernelInput {
                                variant: input("ResolveSubmitWorkRejection"),
                                fields: BTreeMap::from([
                                    (
                                        field("agent_identity"),
                                        named_string("AgentIdentity", "member"),
                                    ),
                                    (
                                        field("agent_runtime_id"),
                                        named_string("AgentRuntimeId", "runtime"),
                                    ),
                                    (field("fence_token"), named_u64("FenceToken", fence)),
                                    (
                                        field("expected_session_id"),
                                        expected_session.map_or(KernelValue::None, |s| {
                                            option_some(named_string("SessionId", s))
                                        }),
                                    ),
                                    (field("origin"), named_variant("WorkOrigin", origin_name)),
                                ]),
                            },
                        );
                        match result {
                            Ok(result) => {
                                assert_eq!(result.next_state, state, "a refusal changes no state");
                                let [answer] = result.effects.as_slice() else {
                                    panic!("one refusal effect")
                                };
                                assert_eq!(answer.variant, effect("SubmitWorkRejected"));
                                let reason = expected.expect("a refusal is required");
                                assert_eq!(
                                    answer.fields.get(&field("reason")),
                                    Some(&named_variant(
                                        "SubmitWorkRejectReasonKind",
                                        &format!("{reason:?}")
                                    ))
                                );
                            }
                            Err(TransitionRefusal::NoMatchingTransition { .. }) => {
                                assert_eq!(expected, None);
                            }
                            Err(TransitionRefusal::AmbiguousTransition { transitions, .. }) => {
                                ambiguities.push(format!("external={externally_addressable} bound={bound} retiring={retiring} origin={origin_name} expected_session={expected_session:?} fence={fence}: {transitions:?}"));
                            }
                            Err(error) => panic!("unexpected refusal: {error}"),
                        }
                        let before = authority.state().clone();
                        let actual = MobMachineMutator::apply(
                            &mut authority,
                            MobMachineInput::ResolveSubmitWorkRejection {
                                agent_identity: AgentIdentity::from("member"),
                                agent_runtime_id: AgentRuntimeId::from("runtime"),
                                fence_token: FenceToken(fence),
                                expected_session_id: expected_session.map(SessionId::from),
                                origin,
                            },
                        );
                        match expected {
                            Some(reason) => {
                                let actual = actual.expect("the existing refusal still applies");
                                let [
                                    MobMachineEffect::SubmitWorkRejected {
                                        reason: actual_reason,
                                        ..
                                    },
                                ] = actual.effects()
                                else {
                                    panic!("one refusal effect")
                                };
                                assert_eq!(*actual_reason, reason);
                            }
                            None => assert!(actual.is_err(), "no refusal should be manufactured"),
                        }
                        assert_eq!(authority.state(), &before);
                    }
                }
            }
        }
    }
    assert_eq!(checked, 144);
    assert!(
        ambiguities.is_empty(),
        "refusal guards overlap:\n{}",
        ambiguities.join("\n")
    );
}

fn identity_reconciliation_fields(
    intent: &str,
    session_creation_receipt: &str,
    retirement_receipt: &str,
    session: &str,
    wiring: &str,
) -> BTreeMap<FieldId, KernelValue> {
    BTreeMap::from([
        (
            field("intent"),
            named_variant("IdentityAuthorityCondition", intent),
        ),
        (
            field("lease"),
            named_variant("IdentityLeaseCondition", "HeldByCurrentIncarnation"),
        ),
        (
            field("replacement"),
            named_variant("IdentityReplacementCondition", "NotRequired"),
        ),
        (field("external_binding_required"), KernelValue::Bool(false)),
        (field("initial_delivery_required"), KernelValue::Bool(false)),
        (
            field("session_creation_receipt"),
            named_variant("IdentityReceiptCondition", session_creation_receipt),
        ),
        (
            field("retirement_receipt"),
            named_variant("IdentityReceiptCondition", retirement_receipt),
        ),
        (
            field("session"),
            named_variant("IdentitySessionCondition", session),
        ),
        (
            field("runtime"),
            named_variant("IdentityResourceCondition", "Matching"),
        ),
        (
            field("member"),
            named_variant("IdentityResourceCondition", "Matching"),
        ),
        (
            field("external_binding_receipt"),
            named_variant("IdentityReceiptCondition", "NotRequired"),
        ),
        (
            field("external_trust"),
            named_variant("IdentityExternalTrustCondition", "NotRequired"),
        ),
        (
            field("external_ceremony"),
            named_variant("IdentityExternalCeremonyCondition", "NotRequired"),
        ),
        (
            field("initial_delivery_receipt"),
            named_variant("IdentityReceiptCondition", "NotRequired"),
        ),
        (
            field("initial_delivery"),
            named_variant("IdentityInitialDeliveryCondition", "NotRequired"),
        ),
        (
            field("wiring"),
            named_variant("IdentityResourceCondition", wiring),
        ),
    ])
}

#[test]
fn applying_typed_input_yields_typed_transition_outcome() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut state: KernelState = kernel.initial_state().expect("initial state");
    // Typed phase identity at the boundary.
    let _: &PhaseId = &state.phase;

    // Typed signal in, typed phase transition out.
    let init = kernel
        .transition_signal(
            &state,
            &KernelSignal {
                variant: signal("Initialize"),
                fields: BTreeMap::new(),
            },
        )
        .expect("initialize");
    let _: &TransitionId = &init.transition;
    assert_eq!(init.transition, transition("Initialize"));
    state = init.next_state;
    assert_eq!(state.phase, phase("Idle"));

    // Typed input in, typed field-keyed fields in and out.
    let register = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("RegisterSession"),
                // Every field the variant DECLARES must be present: the kernel
                // refuses an input missing one, so the registration-owned
                // runtime epoch is part of the fixture, not optional at the
                // wire.
                fields: BTreeMap::from([
                    (field("session_id"), named_string("SessionId", "sess-1")),
                    (field("runtime_epoch_id"), KernelValue::None),
                    (
                        field("initial_run_start_holds"),
                        KernelValue::Set(std::collections::BTreeSet::new()),
                    ),
                ]),
            },
        )
        .expect("register session");
    assert_eq!(register.transition, transition("RegisterSessionIdle"));
    assert_eq!(
        register.next_state.fields.get(&field("session_id")),
        Some(&KernelValue::Map(BTreeMap::from([(
            KernelValue::String("value".into()),
            named_string("SessionId", "sess-1"),
        )])))
    );
    for key in register.next_state.fields.keys() {
        let _: &FieldId = key;
    }
}

/// Phase-1 multi-host BeginSpawnExec observation fields: a local spawn with no
/// placement and no non-portable/secret-bearing observations.
fn begin_spawn_multi_host_fields() -> Vec<(FieldId, KernelValue)> {
    [
        "workgraph_required",
        "rust_bundles_present",
        "per_spawn_external_tools_present",
        "mob_default_external_tools_present",
        "default_llm_client_override_present",
        "host_surface_mcp_allowlist_present",
        "inherited_tool_filter_present",
        "shell_env_present",
        "mcp_stdio_env_present",
        "mcp_http_headers_present",
        "memory_required",
        "mcp_required",
    ]
    .into_iter()
    .map(|name| (field(name), KernelValue::Bool(false)))
    .chain([
        (field("placement"), KernelValue::None),
        (field("resume_session_id"), KernelValue::None),
        (field("placed_spawn_id"), KernelValue::None),
        (field("placed_provision_operation_id"), KernelValue::None),
        (
            field("placed_operation_owner_session_id"),
            KernelValue::None,
        ),
        (
            field("effective_profile_override_present"),
            KernelValue::Bool(false),
        ),
        (
            field("effective_model_override_present"),
            KernelValue::Bool(false),
        ),
        (field("entry_custody"), KernelValue::Bool(false)),
        (field("created_custody"), KernelValue::Bool(false)),
        (
            field("member_work_orders_required"),
            KernelValue::Bool(false),
        ),
    ])
    .collect()
}

/// Phase-1 CommitSpawnMembership local-arm ack fields (all absent).
fn commit_membership_ack_fields() -> Vec<(FieldId, KernelValue)> {
    vec![
        (field("member_peer_endpoint"), KernelValue::None),
        (field("spec_digest_echo"), KernelValue::None),
        (field("ack_engine_version"), KernelValue::None),
        (field("placed_spawn_id"), KernelValue::None),
        (field("provision_operation_id"), KernelValue::None),
        (field("definition_wiring_exempt"), KernelValue::Bool(false)),
    ]
}

#[test]
fn mob_progress_option_order_matches_the_dsl_mutator() {
    use meerkat_machine_schema::catalog::dsl::mob_machine::{
        AgentIdentity, MobMachineAuthority, MobMachineInput, MobMachineMutator,
    };

    let kernel = GeneratedMachineKernel::new(mob_machine());
    let mut state = kernel.initial_state().expect("initial state");
    let mut authority = MobMachineAuthority::new();
    // Cover all seven progress arms, including the first observation with
    // no timestamp, an equal timestamp, a stale timestamp, and u64's edge.
    for (member, at, open, token, arm) in [
        ("worker", 1_000, true, "first", "ChangedOpen"),
        ("worker", 1_000, true, "first", "UnchangedOpenHealthy"),
        ("worker", 61_000, true, "first", "UnchangedOpenDegraded"),
        ("worker", 301_000, true, "first", "UnchangedOpenWedged"),
        ("worker", 60_000, false, "stale", "Stale"),
        ("worker", 301_000, false, "first", "UnchangedIdle"),
        ("worker", 301_001, false, "next", "ChangedIdle"),
        ("edge", u64::MAX - 1, true, "edge", "ChangedOpen"),
        ("edge", u64::MAX, true, "edge", "UnchangedOpenHealthy"),
        ("edge", u64::MAX - 1, false, "stale", "Stale"),
    ] {
        let identity = AgentIdentity::from(member);
        let key = named_string("AgentIdentity", member);
        let in_flight = u64::from(open);
        let outcome = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input("ObserveMemberProgress"),
                    fields: BTreeMap::from([
                        (field("agent_identity"), key.clone()),
                        (field("run_open"), KernelValue::Bool(open)),
                        (field("in_flight_work"), KernelValue::U64(in_flight)),
                        (field("progress_token"), KernelValue::String(token.into())),
                        (field("observed_at_ms"), KernelValue::U64(at)),
                    ]),
                },
            )
            .expect("progress observation is accepted");
        assert_eq!(
            outcome.transition,
            transition(&format!("ObserveMemberProgress{arm}Running"))
        );
        assert!(outcome.effects.is_empty());
        if arm == "Stale" {
            assert_eq!(
                outcome.next_state, state,
                "a stale observation changes nothing"
            );
        }
        state = outcome.next_state;
        let applied = MobMachineMutator::apply(
            &mut authority,
            MobMachineInput::ObserveMemberProgress {
                agent_identity: identity.clone(),
                run_open: open,
                in_flight_work: in_flight,
                progress_token: token.into(),
                observed_at_ms: at,
            },
        )
        .expect("DSL progress observation is accepted");
        assert!(applied.effects().is_empty());
        let typed = authority.state();
        // Compare every state field this input can update, not just which
        // arm the interpreter reports. The first observation must populate
        // these maps instead of silently taking the stale/no-op arm.
        for (name, expected) in [
            (
                "member_last_observed_at_ms",
                KernelValue::U64(typed.member_last_observed_at_ms[&identity]),
            ),
            (
                "member_last_progress_at_ms",
                KernelValue::U64(typed.member_last_progress_at_ms[&identity]),
            ),
            (
                "member_last_progress_event",
                named_variant(
                    "MemberProgressEventKind",
                    &format!("{:?}", typed.member_last_progress_event[&identity]),
                ),
            ),
            (
                "member_health_class",
                named_variant(
                    "MemberHealthClass",
                    &format!("{:?}", typed.member_health_class[&identity]),
                ),
            ),
            (
                "member_run_open",
                KernelValue::Bool(typed.member_run_open[&identity]),
            ),
            (
                "member_in_flight_work",
                KernelValue::U64(typed.member_in_flight_work[&identity]),
            ),
            (
                "member_progress_tokens",
                KernelValue::String(typed.member_progress_tokens[&identity].clone()),
            ),
        ] {
            let KernelValue::Map(actual) = &state.fields[&field(name)] else {
                panic!("{name} must be a map");
            };
            assert_eq!(
                actual.get(&key),
                Some(&expected),
                "{name} at {member}/{at}/{arm}"
            );
        }
    }
}

#[test]
fn mob_spawn_produces_typed_effect_variants() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let state = kernel.initial_state().expect("initial state");
    assert_eq!(state.phase, phase("Running"));
    let profile_material_digest = "profile.worker.1";

    let authorized: TransitionOutcome = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("AuthorizeSpawnProfile"),
                fields: BTreeMap::from([
                    (
                        field("agent_identity"),
                        named_string("AgentIdentity", "agent.worker"),
                    ),
                    (
                        field("profile_name"),
                        KernelValue::String("worker".to_owned()),
                    ),
                    (field("model"), KernelValue::String("test-model".to_owned())),
                    (
                        field("profile_material_digest"),
                        KernelValue::String(profile_material_digest.to_owned()),
                    ),
                    (
                        field("tool_config_digest"),
                        KernelValue::String("tool-config.worker.1".to_owned()),
                    ),
                    (
                        field("skills_digest"),
                        KernelValue::String("skills.worker.1".to_owned()),
                    ),
                    (field("provider_params_digest"), KernelValue::None),
                    (field("output_schema_digest"), KernelValue::None),
                    (field("external_addressable"), KernelValue::Bool(false)),
                    (field("resolved_spec_digest"), KernelValue::None),
                ]),
            },
        )
        .expect("authorize spawn profile");
    assert_eq!(
        authorized.transition,
        transition("AuthorizeSpawnProfileRunning")
    );

    // Spawn-exec ladder: `BeginSpawnExec` opens the phase, then
    // `CommitSpawnMembership` (renamed from `Spawn`) establishes membership and
    // emits `RequestRuntimeBinding`.
    let spawn_fields = || {
        BTreeMap::from([
            (
                field("agent_identity"),
                named_string("AgentIdentity", "agent.worker"),
            ),
            (
                field("agent_runtime_id"),
                named_string("AgentRuntimeId", "runtime.worker.1"),
            ),
            (field("fence_token"), named_u64("FenceToken", 1)),
            (field("generation"), named_u64("Generation", 0)),
            (
                field("profile_material_digest"),
                KernelValue::String(profile_material_digest.to_owned()),
            ),
            (field("external_addressable"), KernelValue::Bool(false)),
            (
                field("runtime_mode"),
                named_variant("SpawnPolicyRuntimeMode", "AutonomousHost"),
            ),
            (
                field("bridge_session_id"),
                option_some(named_string("SessionId", "bridge.worker.1")),
            ),
            (field("replacing"), KernelValue::None),
        ])
    };
    let opened: TransitionOutcome = kernel
        .transition(
            &authorized.next_state,
            &KernelInput {
                variant: input("BeginSpawnExec"),
                fields: {
                    let mut fields = spawn_fields();
                    fields.extend(begin_spawn_multi_host_fields());
                    fields
                },
            },
        )
        .expect("begin spawn exec");
    assert_eq!(opened.transition, transition("BeginSpawnExecFresh"));

    let outcome: TransitionOutcome = kernel
        .transition(
            &opened.next_state,
            &KernelInput {
                variant: input("CommitSpawnMembership"),
                fields: {
                    let mut fields = spawn_fields();
                    fields.extend(commit_membership_ack_fields());
                    fields
                },
            },
        )
        .expect("commit spawn membership");

    assert_eq!(outcome.transition, transition("CommitSpawnMembershipFresh"));
    for emitted in &outcome.effects {
        let _: &EffectVariantId = &emitted.variant;
        let _: &BTreeMap<FieldId, KernelValue> = &emitted.fields;
    }
    assert!(
        outcome
            .effects
            .iter()
            .any(|emitted| emitted.variant == effect("RequestRuntimeBinding"))
    );
}

#[test]
fn mob_identity_reconciliation_uses_the_schema_helper_without_state() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let state = kernel.initial_state().expect("initial state");
    let outcome = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("ClassifyIdentityReconciliation"),
                // A later unavailable resource must not stall the independent
                // session obligation.
                fields: identity_reconciliation_fields(
                    "PresentCreateIfAbsent",
                    "Missing",
                    "NotRequired",
                    "Missing",
                    "Unavailable",
                ),
            },
        )
        .expect("identity reconciliation classification");

    assert_eq!(
        outcome.transition,
        transition("ClassifyIdentityReconciliationRunning")
    );
    assert_eq!(outcome.next_state, state);
    assert_eq!(outcome.effects.len(), 1);
    assert_eq!(
        outcome.effects[0].variant,
        effect("IdentityReconciliationClassified")
    );
    assert_eq!(
        outcome.effects[0].fields.get(&field("decision")),
        Some(&named_variant(
            "IdentityReconcileDecision",
            "EnsureSessionAuthority"
        ))
    );
}

#[test]
fn mob_identity_reconciliation_uses_one_wiring_obligation_for_ensure_and_cleanup() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let state = kernel.initial_state().expect("initial state");
    let cases = [
        (
            "PresentRequireExisting",
            "NotRequired",
            "NotRequired",
            "Matching",
            "Divergent",
        ),
        (
            "PresentRequireExisting",
            "NotRequired",
            "NotRequired",
            "Malformed",
            "Matching",
        ),
        ("Absent", "NotRequired", "Missing", "Malformed", "Matching"),
    ];

    for (intent, session_creation_receipt, retirement_receipt, session, wiring) in cases {
        let outcome = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input("ClassifyIdentityReconciliation"),
                    fields: identity_reconciliation_fields(
                        intent,
                        session_creation_receipt,
                        retirement_receipt,
                        session,
                        wiring,
                    ),
                },
            )
            .expect("identity reconciliation classification");

        assert_eq!(outcome.next_state, state);
        assert_eq!(
            outcome.effects[0].fields.get(&field("decision")),
            Some(&named_variant(
                "IdentityReconcileDecision",
                "ReconcileWiring"
            ))
        );
    }
}

#[test]
fn mob_spawn_rejects_unauthorized_addressability() {
    let kernel = GeneratedMachineKernel::new(mob_machine());
    let state = kernel.initial_state().expect("initial state");
    let profile_material_digest = "profile.worker.1";

    let authorized = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("AuthorizeSpawnProfile"),
                fields: BTreeMap::from([
                    (
                        field("agent_identity"),
                        named_string("AgentIdentity", "agent.worker"),
                    ),
                    (
                        field("profile_name"),
                        KernelValue::String("worker".to_owned()),
                    ),
                    (field("model"), KernelValue::String("test-model".to_owned())),
                    (
                        field("profile_material_digest"),
                        KernelValue::String(profile_material_digest.to_owned()),
                    ),
                    (
                        field("tool_config_digest"),
                        KernelValue::String("tool-config.worker.1".to_owned()),
                    ),
                    (
                        field("skills_digest"),
                        KernelValue::String("skills.worker.1".to_owned()),
                    ),
                    (field("provider_params_digest"), KernelValue::None),
                    (field("output_schema_digest"), KernelValue::None),
                    (field("external_addressable"), KernelValue::Bool(false)),
                    (field("resolved_spec_digest"), KernelValue::None),
                ]),
            },
        )
        .expect("authorize spawn profile");

    // The addressability admission guard lives on the `BeginSpawnExec` opener
    // (the ladder entry that carries the original `Spawn` admission guards), so
    // a mismatched `external_addressable` is rejected there.
    let refusal = kernel
        .transition(
            &authorized.next_state,
            &KernelInput {
                variant: input("BeginSpawnExec"),
                fields: BTreeMap::from([
                    (
                        field("agent_identity"),
                        named_string("AgentIdentity", "agent.worker"),
                    ),
                    (
                        field("agent_runtime_id"),
                        named_string("AgentRuntimeId", "runtime.worker.1"),
                    ),
                    (field("fence_token"), named_u64("FenceToken", 1)),
                    (field("generation"), named_u64("Generation", 0)),
                    (
                        field("profile_material_digest"),
                        KernelValue::String(profile_material_digest.to_owned()),
                    ),
                    (field("external_addressable"), KernelValue::Bool(true)),
                    (
                        field("runtime_mode"),
                        named_variant("SpawnPolicyRuntimeMode", "AutonomousHost"),
                    ),
                    (
                        field("bridge_session_id"),
                        option_some(named_string("SessionId", "bridge.worker.1")),
                    ),
                    (field("replacing"), KernelValue::None),
                ])
                .into_iter()
                .chain(begin_spawn_multi_host_fields())
                .collect(),
            },
        )
        .expect_err("addressability must match spawn profile authorization");

    match refusal {
        TransitionRefusal::NoMatchingTransition {
            phase: refused_phase,
            trigger: RouteVariantId::Input(variant),
            ..
        } => {
            assert_eq!(refused_phase, phase("Running"));
            assert_eq!(variant, input("BeginSpawnExec"));
        }
        other => panic!("expected BeginSpawnExec NoMatchingTransition, got {other:?}"),
    }
}

#[test]
fn unknown_input_refusal_carries_typed_identities() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let state = kernel.initial_state().expect("initial state");
    let refusal = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("DoesNotExist"),
                fields: BTreeMap::new(),
            },
        )
        .expect_err("unknown input");
    match refusal {
        TransitionRefusal::UnknownInputVariant { machine, variant } => {
            // Typed identities, not strings.
            let _: MachineId = machine;
            let _: InputVariantId = variant.clone();
            assert_eq!(variant, input("DoesNotExist"));
        }
        other => panic!("expected UnknownInputVariant, got {other:?}"),
    }
}

#[test]
fn unknown_signal_refusal_carries_typed_identities() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let state = kernel.initial_state().expect("initial state");
    let refusal = kernel
        .transition_signal(
            &state,
            &KernelSignal {
                variant: signal("DoesNotExist"),
                fields: BTreeMap::new(),
            },
        )
        .expect_err("unknown signal");
    match refusal {
        TransitionRefusal::UnknownSignalVariant { machine, variant } => {
            let _: MachineId = machine;
            let _: SignalVariantId = variant.clone();
            assert_eq!(variant, signal("DoesNotExist"));
        }
        other => panic!("expected UnknownSignalVariant, got {other:?}"),
    }
}

#[test]
fn no_matching_transition_refusal_carries_typed_route_variant() {
    // Send a well-formed input that has no matching transition from the initial phase.
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let state = kernel.initial_state().expect("initial state");
    let refusal = kernel
        .transition(
            &state,
            &KernelInput {
                variant: input("RegisterSession"),
                fields: BTreeMap::from([
                    (field("session_id"), named_string("SessionId", "sess-early")),
                    (field("runtime_epoch_id"), KernelValue::None),
                    (
                        field("initial_run_start_holds"),
                        KernelValue::Set(std::collections::BTreeSet::new()),
                    ),
                ]),
            },
        )
        .expect_err("no matching transition from Initializing");
    match refusal {
        TransitionRefusal::NoMatchingTransition {
            machine,
            phase: refused_phase,
            trigger,
        } => {
            let _: MachineId = machine;
            let _: PhaseId = refused_phase.clone();
            assert_eq!(refused_phase, phase("Initializing"));
            match trigger {
                RouteVariantId::Input(variant) => {
                    assert_eq!(variant, input("RegisterSession"));
                }
                RouteVariantId::Signal(_) => {
                    panic!("expected Input route variant, got Signal")
                }
            }
        }
        other => panic!("expected NoMatchingTransition, got {other:?}"),
    }
}

#[test]
fn named_variant_kernel_values_carry_typed_enum_identities() {
    let enum_name = enum_type("WorkOrigin");
    let variant = enum_variant("Internal");
    let value = KernelValue::NamedVariant {
        enum_name: enum_name.clone(),
        variant: variant.clone(),
    };
    match &value {
        KernelValue::NamedVariant {
            enum_name: got_enum,
            variant: got_variant,
        } => {
            let _: &EnumTypeId = got_enum;
            let _: &EnumVariantId = got_variant;
            assert_eq!(got_enum, &enum_name);
            assert_eq!(got_variant, &variant);
        }
        other => panic!("expected NamedVariant, got {other:?}"),
    }
}

#[test]
fn kernel_state_serde_round_trips_with_typed_ids_as_strings() {
    let state = KernelState {
        phase: phase("Attached"),
        fields: BTreeMap::from([
            (field("session_id"), KernelValue::String("sess-1".into())),
            (field("active_runs"), KernelValue::U64(3)),
            (
                field("origin"),
                KernelValue::NamedVariant {
                    enum_name: enum_type("WorkOrigin"),
                    variant: enum_variant("External"),
                },
            ),
        ]),
    };

    let encoded = serde_json::to_string(&state).expect("serialize");
    // Typed ID slugs render as plain strings in the wire form.
    assert!(
        encoded.contains("\"Attached\""),
        "phase should serialize as slug string: {encoded}"
    );
    assert!(
        encoded.contains("\"session_id\""),
        "field keys should serialize as slug strings: {encoded}"
    );
    assert!(
        encoded.contains("\"WorkOrigin\""),
        "enum type slugs should serialize as strings: {encoded}"
    );
    assert!(
        encoded.contains("\"External\""),
        "enum variant slugs should serialize as strings: {encoded}"
    );

    let decoded: KernelState = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, state);

    // The decoded identities are still typed newtypes.
    let _: PhaseId = decoded.phase.clone();
    for key in decoded.fields.keys() {
        let _: &FieldId = key;
    }
}

#[test]
fn kernel_input_signal_effect_serde_round_trip_with_typed_ids() {
    let input_msg = KernelInput {
        variant: input("RegisterSession"),
        fields: BTreeMap::from([
            (field("session_id"), KernelValue::String("sess-1".into())),
            (field("runtime_epoch_id"), KernelValue::None),
        ]),
    };
    // KernelInput/Signal/Effect don't derive Serialize themselves, so round-trip
    // through the KernelValue surface which is the serde-visible layer.
    let field_map_json =
        serde_json::to_string(&input_msg.fields).expect("serialize typed field map");
    let decoded: BTreeMap<FieldId, KernelValue> =
        serde_json::from_str(&field_map_json).expect("deserialize typed field map");
    assert_eq!(decoded, input_msg.fields);
    for key in decoded.keys() {
        let _: &FieldId = key;
    }

    // Effects and signals use the same typed field shape; cover the effect
    // explicitly so regressions in its typed surface fail this test.
    let emitted = KernelEffect {
        variant: effect("RequestRuntimeBinding"),
        fields: BTreeMap::from([(
            field("bridge_session_id"),
            KernelValue::String("bridge.worker.1".into()),
        )]),
    };
    let effect_fields_json =
        serde_json::to_string(&emitted.fields).expect("serialize typed effect fields");
    let decoded_effect_fields: BTreeMap<FieldId, KernelValue> =
        serde_json::from_str(&effect_fields_json).expect("deserialize typed effect fields");
    assert_eq!(decoded_effect_fields, emitted.fields);
    let _: EffectVariantId = emitted.variant.clone();

    let sig = KernelSignal {
        variant: signal("Initialize"),
        fields: BTreeMap::new(),
    };
    let _: SignalVariantId = sig.variant.clone();
    let _: InputVariantId = input_msg.variant.clone();
}

// Canonical relation coverage complements the actual runtime owner tests:
// this oracle rejects overlapping guards rather than picking the first one.
mod auth_freshness_boundary {
    use super::*;
    use meerkat_machine_schema::catalog::dsl::dsl_auth_machine;

    fn acquired_credential() -> (GeneratedMachineKernel, KernelState) {
        let kernel = GeneratedMachineKernel::new(dsl_auth_machine());
        let initial = kernel
            .initial_state()
            .expect("actual AuthMachine initial state");
        let acquired = kernel
            .transition(
                &initial,
                &KernelInput {
                    variant: input("Acquire"),
                    fields: BTreeMap::from([
                        (field("expires_at_ts"), option_some(KernelValue::U64(1_000))),
                        (field("credential_published_at_millis"), KernelValue::U64(1)),
                        (field("credential_material_fingerprint"), KernelValue::None),
                    ]),
                },
            )
            .expect("actual Acquire must publish the credential");
        assert_eq!(acquired.transition, transition("Acquire"));
        assert_eq!(acquired.next_state.phase, phase("Valid"));
        assert_eq!(
            acquired
                .next_state
                .fields
                .get(&field("credential_generation")),
            Some(&KernelValue::U64(1)),
        );
        (kernel, acquired.next_state)
    }

    fn observe(
        kernel: &GeneratedMachineKernel,
        state: &KernelState,
        now_ts: u64,
        refresh_window_secs: u64,
    ) -> TransitionOutcome {
        kernel
            .transition(
                state,
                &KernelInput {
                    variant: input("ObserveCredentialFreshness"),
                    fields: BTreeMap::from([
                        (field("now_ts"), KernelValue::U64(now_ts)),
                        (
                            field("refresh_window_secs"),
                            KernelValue::U64(refresh_window_secs),
                        ),
                    ]),
                },
            )
            .expect("freshness observation must have one unique canonical transition")
    }

    fn assert_expired(outcome: &TransitionOutcome) {
        assert_eq!(
            outcome.transition,
            transition("ObserveCredentialFreshnessExpiredFromValid")
        );
        assert_eq!(outcome.next_state.phase, phase("Expired"));
        assert_eq!(outcome.effects.len(), 1);
        assert_eq!(outcome.effects[0].variant, effect("EmitLifecycleEvent"));
        assert_eq!(
            outcome.effects[0].fields.get(&field("expires_at")),
            Some(&option_some(KernelValue::U64(1_000))),
        );
        assert_eq!(
            outcome.effects[0]
                .fields
                .get(&field("credential_generation")),
            Some(&KernelValue::U64(1)),
        );
    }

    #[test]
    fn zero_window_exact_expiry_has_one_expired_transition() {
        let (kernel, acquired) = acquired_credential();
        let before = observe(&kernel, &acquired, 999, 0);
        assert_eq!(
            before.transition,
            transition("ObserveCredentialFreshnessValid")
        );
        assert_eq!(before.next_state.phase, phase("Valid"));
        let at_expiry = observe(&kernel, &before.next_state, 1_000, 0);
        assert_expired(&at_expiry);
    }

    #[test]
    fn normal_window_boundary_remains_valid_until_expiry() {
        let (kernel, acquired) = acquired_credential();
        let at_window_boundary = observe(&kernel, &acquired, 940, 60);
        assert_eq!(
            at_window_boundary.transition,
            transition("ObserveCredentialFreshnessValid")
        );
        assert_eq!(at_window_boundary.next_state.phase, phase("Valid"));
        let at_expiry = observe(&kernel, &at_window_boundary.next_state, 1_000, 60);
        assert_expired(&at_expiry);
    }
}

/// Replaying retirement recovery must not invalidate an unchanged topology.
/// The signal currently has no runtime caller, but the public machine API and
/// TLC can reach it. Exercise both peer-only and session-bound live members.
#[test]
fn mob_retiring_recovery_replay_changes_no_state_and_emits_nothing() {
    use meerkat_machine_schema::catalog::dsl::mob_machine::{
        AgentIdentity, AgentRuntimeId, FenceToken, Generation, MobMachineAuthority,
        MobMachineSignal, MobMemberState, SessionId, SpawnPolicyRuntimeMode,
    };

    let kernel = GeneratedMachineKernel::new(mob_machine());
    let mut failures = Vec::new();
    for bound in [false, true] {
        let identity = AgentIdentity::from("member");
        let runtime = AgentRuntimeId::from("runtime");
        let mut authority = MobMachineAuthority::new();
        let mut state = kernel.initial_state().expect("initial Mob state");
        let roster = KernelSignal {
            variant: signal("RecoverRosterMember"),
            fields: BTreeMap::from([
                (
                    field("agent_identity"),
                    named_string("AgentIdentity", "member"),
                ),
                (
                    field("agent_runtime_id"),
                    named_string("AgentRuntimeId", "runtime"),
                ),
                (field("fence_token"), named_u64("FenceToken", 1)),
                (field("generation"), named_u64("Generation", 1)),
                (field("profile_name"), KernelValue::String("worker".into())),
                (
                    field("runtime_mode"),
                    named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
                ),
                (field("external_addressable"), KernelValue::Bool(false)),
            ]),
        };
        state = kernel
            .transition_signal(&state, &roster)
            .expect("recover roster")
            .next_state;
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                profile_name: "worker".into(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: false,
            })
            .expect("recover typed roster");
        if bound {
            state = kernel
                .transition_signal(
                    &state,
                    &KernelSignal {
                        variant: signal("RecoverMemberSessionBinding"),
                        fields: BTreeMap::from([
                            (
                                field("agent_identity"),
                                named_string("AgentIdentity", "member"),
                            ),
                            (
                                field("agent_runtime_id"),
                                named_string("AgentRuntimeId", "runtime"),
                            ),
                            (
                                field("bridge_session_id"),
                                named_string("SessionId", "current"),
                            ),
                            (field("replacing"), KernelValue::None),
                        ]),
                    },
                )
                .expect("recover session binding")
                .next_state;
            authority
                .apply_signal(MobMachineSignal::RecoverMemberSessionBinding {
                    agent_identity: identity.clone(),
                    agent_runtime_id: runtime.clone(),
                    bridge_session_id: SessionId::from("current"),
                    replacing: None,
                })
                .expect("recover typed session binding");
        }
        let recovery = KernelSignal {
            variant: signal("RecoverRosterMemberRetiring"),
            fields: BTreeMap::from([
                (
                    field("agent_identity"),
                    named_string("AgentIdentity", "member"),
                ),
                (
                    field("agent_runtime_id"),
                    named_string("AgentRuntimeId", "runtime"),
                ),
                (field("fence_token"), named_u64("FenceToken", 1)),
                (field("generation"), named_u64("Generation", 1)),
                (
                    field("session_id"),
                    if bound {
                        option_some(named_string("SessionId", "current"))
                    } else {
                        KernelValue::None
                    },
                ),
                (field("host_id"), KernelValue::None),
            ]),
        };
        let typed_recovery = MobMachineSignal::RecoverRosterMemberRetiring {
            agent_identity: identity,
            agent_runtime_id: runtime.clone(),
            fence_token: FenceToken(1),
            generation: Generation(1),
            session_id: bound.then(|| SessionId::from("current")),
            host_id: None,
        };
        let epoch_before = authority.state().topology_epoch;
        let first = kernel
            .transition_signal(&state, &recovery)
            .expect("fresh retirement recovery");
        assert_eq!(
            first.transition,
            transition("RecoverRosterMemberRetiringRunning")
        );
        assert!(first.effects.is_empty());
        let typed_first = authority
            .apply_signal(typed_recovery.clone())
            .expect("typed fresh retirement recovery");
        assert!(typed_first.effects().is_empty());
        assert_eq!(
            authority.state().member_state_markers.get(&runtime),
            Some(&MobMemberState::Retiring)
        );
        assert!(authority.state().live_runtime_ids.contains(&runtime));
        assert_eq!(authority.state().topology_epoch, epoch_before + 1);
        let after_first = authority.state().clone();

        let second = kernel.transition_signal(&first.next_state, &recovery);
        let typed_second = authority
            .apply_signal(typed_recovery)
            .expect("typed retirement replay");
        assert!(typed_second.effects().is_empty(), "replay emits no effect");
        if authority.state() != &after_first {
            failures.push(format!(
                "bound={bound}: typed replay changed state; epoch {} -> {}",
                after_first.topology_epoch,
                authority.state().topology_epoch
            ));
        }
        match second {
            Ok(second) => {
                assert_eq!(
                    second.transition,
                    transition("RecoverRosterMemberRetiringReplay")
                );
                assert_eq!(
                    second.next_state, first.next_state,
                    "every kernel field stays unchanged"
                );
                assert!(second.effects.is_empty(), "kernel replay emits no effect");
            }
            Err(error) => {
                failures.push(format!("bound={bound}: exhaustive replay refused: {error}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "retirement replay violated idempotence:\n{}",
        failures.join("\n")
    );
}

#[test]
fn meerkat_agreeing_recovered_record_classifiers_preserve_answers() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let state = kernel
        .transition_signal(
            &kernel.initial_state().expect("initial state"),
            &KernelSignal {
                variant: signal("Initialize"),
                fields: BTreeMap::new(),
            },
        )
        .expect("initialize")
        .next_state;
    let mut failures = Vec::new();
    let mut checked = 0;
    for kind in [
        "BackgroundToolCapacitySlot",
        "BackgroundToolOp",
        "MobMemberChild",
        "DetachedJobWait",
    ] {
        for status in [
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
        ] {
            for witnesses in 0_u8..8 {
                checked += 1;
                let nonterminal =
                    matches!(status, "Absent" | "Provisioning" | "Running" | "Retiring");
                let expected = if kind == "BackgroundToolCapacitySlot" {
                    Some((
                        "ClassifyRecoveredOperationRecordCapacitySlotDiscardIdle",
                        "DiscardRecoveredOperationRecord",
                    ))
                } else if (!nonterminal && witnesses == 7)
                    || (kind == "DetachedJobWait" && status == "Running" && witnesses == 0)
                {
                    Some((
                        "ClassifyRecoveredOperationRecordRetainIdle",
                        "RetainTerminalRecord",
                    ))
                } else if nonterminal && witnesses == 0 {
                    Some((
                        "ClassifyRecoveredOperationRecordDiscardIdle",
                        "DiscardRecoveredOperationRecord",
                    ))
                } else {
                    None
                };
                let result = kernel.transition(
                    &state,
                    &KernelInput {
                        variant: input("ClassifyRecoveredOperationRecord"),
                        fields: BTreeMap::from([
                            (
                                field("operation_id"),
                                KernelValue::String("operation".into()),
                            ),
                            (field("status"), named_variant("OperationStatus", status)),
                            (field("kind"), named_variant("OperationKind", kind)),
                            (
                                field("terminal_outcome_present"),
                                KernelValue::Bool(witnesses & 1 != 0),
                            ),
                            (
                                field("terminal_payload_present"),
                                KernelValue::Bool(witnesses & 2 != 0),
                            ),
                            (
                                field("completion_sequence_present"),
                                KernelValue::Bool(witnesses & 4 != 0),
                            ),
                            (field("source"), KernelValue::None),
                        ]),
                    },
                );
                match (expected, result) {
                    (Some((arm, answer)), Ok(result)) => {
                        assert_eq!(result.transition, transition(arm));
                        assert_eq!(result.next_state, state);
                        assert_eq!(result.effects, vec![KernelEffect {
                            variant: effect(answer),
                            fields: BTreeMap::from([(field("operation_id"), KernelValue::String("operation".into()))]),
                        }]);
                    }
                    (None, Err(TransitionRefusal::NoMatchingTransition { .. })) => {}
                    (expected, actual) => failures.push(format!("kind={kind} status={status} witnesses={witnesses}: expected {expected:?}, got {actual:?}")),
                }
            }
        }
    }
    assert_eq!(checked, 320);
    assert!(
        failures.is_empty(),
        "recovered record classification changed:\n{}",
        failures.join("\n")
    );
}

/// The TLC trace reaches both obligations in Attached by reusing a replacement
/// id. Current runtime producers mint independent UUIDs. The other phase rows
/// below check dispatch directly; they are not claims of TLC reachability.
#[test]
fn meerkat_agreeing_recovery_cancellations_preserve_state_and_effect() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut failures = Vec::new();
    let mut checked = 0;
    for phase_name in ["Idle", "Attached", "Running", "Retired", "Stopped"] {
        for (context, result_obligation, ended, expected_arm) in [
            (None, None, 0, None),
            (Some(("replacement", "session")), None, 0, Some("Context")),
            (
                None,
                Some(("replacement", "session")),
                0,
                Some("DelegationResult"),
            ),
            (
                Some(("replacement", "session")),
                Some(("replacement", "session")),
                0,
                Some("Context"),
            ),
            (
                Some(("other", "session")),
                Some(("replacement", "session")),
                0,
                Some("DelegationResult"),
            ),
            (
                Some(("replacement", "session")),
                Some(("other", "session")),
                0,
                Some("Context"),
            ),
            (
                Some(("replacement", "other")),
                Some(("replacement", "session")),
                0,
                Some("DelegationResult"),
            ),
            (
                Some(("replacement", "session")),
                Some(("replacement", "other")),
                0,
                Some("Context"),
            ),
            (
                Some(("replacement", "session")),
                Some(("replacement", "session")),
                1,
                None,
            ),
            (
                Some(("replacement", "session")),
                Some(("replacement", "session")),
                2,
                None,
            ),
        ] {
            checked += 1;
            let mut state = kernel.initial_state().expect("initial state");
            state.phase = phase(phase_name);
            for (prefix, obligation) in [("context", context), ("result", result_obligation)] {
                if let Some((replacement, session)) = obligation {
                    for (suffix, value) in [("replacement", replacement), ("session", session)] {
                        state.fields.insert(
                            field(&format!("live_{prefix}_recovery_{suffix}_by_channel")),
                            KernelValue::Map(BTreeMap::from([(
                                KernelValue::String("closing".into()),
                                KernelValue::String(value.into()),
                            )])),
                        );
                    }
                }
            }
            if ended == 1 {
                state.fields.insert(
                    field("live_cancelled_recovery_channels"),
                    KernelValue::Set(std::collections::BTreeSet::from([KernelValue::String(
                        "replacement".into(),
                    )])),
                );
            } else if ended == 2 {
                state.fields.insert(
                    field("live_channel_session_by_channel"),
                    KernelValue::Map(BTreeMap::from([(
                        KernelValue::String("replacement".into()),
                        KernelValue::String("session".into()),
                    )])),
                );
            }
            let mut fields = BTreeMap::from([
                (field("session_id"), KernelValue::String("session".into())),
                (
                    field("closing_channel_id"),
                    KernelValue::String("closing".into()),
                ),
                (
                    field("replacement_channel_id"),
                    KernelValue::String("replacement".into()),
                ),
            ]);
            let effect_fields = fields.clone();
            for name in [
                "retained_sessions",
                "retained_cursors",
                "retained_digests",
                "retained_commits",
                "retained_dispositions",
                "retained_append_by_cursor",
            ] {
                fields.insert(field(name), KernelValue::Map(BTreeMap::new()));
            }
            let result = kernel.transition(
                &state,
                &KernelInput {
                    variant: input("CancelLiveRecoveryObligation"),
                    fields,
                },
            );
            match (expected_arm, result) {
                (Some(arm), Ok(result)) => {
                    assert_eq!(result.transition, transition(&format!("CancelLive{arm}RecoveryObligation{phase_name}")));
                    let mut expected = state.clone();
                    expected.fields.insert(field("live_cancelled_recovery_channels"), KernelValue::Set(std::collections::BTreeSet::from([KernelValue::String("replacement".into())])));
                    assert_eq!(result.next_state, expected);
                    assert_eq!(result.effects, vec![KernelEffect { variant: effect("LiveRecoveryObligationCancelled"), fields: effect_fields }]);
                }
                (None, Err(TransitionRefusal::NoMatchingTransition { .. })) => {}
                (expected, actual) => failures.push(format!("phase={phase_name}, context={context:?}, result={result_obligation:?}, ended={ended}: expected {expected:?}, got {actual:?}")),
            }
        }
    }
    assert_eq!(checked, 50);
    assert!(
        failures.is_empty(),
        "recovery cancellation changed:\n{}",
        failures.join("\n")
    );
}

#[test]
fn meerkat_agreeing_handoff_replays_preserve_claimed_and_realized_records() {
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let record = |record_phase: &str| KernelValue::Named {
        type_name: NamedTypeId::parse("ModelRoutingHandoffRecord").expect("record type"),
        value: Box::new(KernelValue::Map(BTreeMap::from([
            (
                KernelValue::String("phase".into()),
                named_variant("RoutingHandoffPhase", record_phase),
            ),
            (
                KernelValue::String("originating_run".into()),
                KernelValue::String("run".into()),
            ),
            (
                KernelValue::String("target_model".into()),
                KernelValue::String("model".into()),
            ),
            (
                KernelValue::String("applied_model".into()),
                if record_phase == "Realized" {
                    option_some(named_string("RoutingAppliedModel", "model"))
                } else {
                    KernelValue::None
                },
            ),
            (
                KernelValue::String("denial_reason".into()),
                KernelValue::None,
            ),
        ]))),
    };
    for phase_name in ["Idle", "Attached", "Running"] {
        for record_phase in ["Claimed", "Realized"] {
            let observed = record(record_phase);
            let mut state = kernel.initial_state().expect("initial state");
            state.phase = phase(phase_name);
            state.fields.insert(
                field("session_id"),
                option_some(named_string("SessionId", "session")),
            );
            state.fields.insert(
                field("model_routing_handoff"),
                KernelValue::Map(BTreeMap::from([(
                    KernelValue::String("request".into()),
                    observed.clone(),
                )])),
            );
            let result = kernel
                .transition(
                    &state,
                    &KernelInput {
                        variant: input("ClaimModelRoutingHandoff"),
                        fields: BTreeMap::from([
                            (field("request_id"), KernelValue::String("request".into())),
                            (field("observed"), observed),
                            (field("record"), record("Claimed")),
                        ]),
                    },
                )
                .expect("one replay arm");
            assert_eq!(
                result.transition,
                transition(&format!(
                    "ClaimModelRoutingHandoffAlready{record_phase}{phase_name}"
                ))
            );
            assert_eq!(result.next_state, state);
            assert!(result.effects.is_empty());
        }
    }
}

/// Exercise dispatch from recovered states. A missing operation and an explicit
/// Absent status are separate refusals. Seed both marker bits independently,
/// including old marks on closed operations, to catch edits on refusal or replay.
#[test]
fn meerkat_owner_reload_records_only_open_operations_and_preserves_every_other_field() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineAuthority as Authority, MeerkatMachineInput as Input,
        MeerkatMachineMutator as Mutator, MeerkatMachineState as State,
        MeerkatMachineTransitionError as Error, MeerkatMachineTransitionTrigger as Trigger,
        MeerkatPhase as Phase, OperationStatus as Status, PreRunPhase, RunId,
    };
    use std::collections::BTreeSet;

    const TARGET: &str = "leaving";
    const PEER: &str = "peer";
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let machine = MachineId::parse("MeerkatMachine").expect("machine id");
    let initial = kernel.initial_state().expect("initial state");
    let marker = field("op_left_at_owner_reload");
    assert_eq!(
        initial.fields.get(&marker),
        Some(&KernelValue::Set(BTreeSet::new()))
    );
    assert!(State::default().op_left_at_owner_reload.is_empty());

    let request = KernelInput {
        variant: input("RecordOperationLeftAtOwnerReload"),
        fields: BTreeMap::from([(field("operation_id"), KernelValue::String(TARGET.into()))]),
    };
    let record = Input::RecordOperationLeftAtOwnerReload {
        operation_id: TARGET.into(),
    };
    let set = |ids: &BTreeSet<String>| {
        KernelValue::Set(ids.iter().cloned().map(KernelValue::String).collect())
    };
    let markers: [&[&str]; 4] = [&[], &[PEER], &[TARGET], &[TARGET, PEER]];
    let mut accepted = 0;
    let mut refused = 0;
    for (name, source) in [
        ("Initializing", Phase::Initializing),
        ("Idle", Phase::Idle),
        ("Attached", Phase::Attached),
        ("Running", Phase::Running),
        ("Retired", Phase::Retired),
        ("Stopped", Phase::Stopped),
        ("Destroyed", Phase::Destroyed),
    ] {
        for (label, status) in [
            ("missing", None),
            ("Absent", Some(Status::Absent)),
            ("Provisioning", Some(Status::Provisioning)),
            ("Running", Some(Status::Running)),
            ("Retiring", Some(Status::Retiring)),
            ("Completed", Some(Status::Completed)),
            ("Failed", Some(Status::Failed)),
            ("Aborted", Some(Status::Aborted)),
            ("Cancelled", Some(Status::Cancelled)),
            ("Retired", Some(Status::Retired)),
            ("Terminated", Some(Status::Terminated)),
        ] {
            let open = matches!(
                status,
                Some(Status::Provisioning | Status::Running | Status::Retiring)
            );
            let allow = open && !matches!(source, Phase::Initializing | Phase::Destroyed);
            for marks in markers {
                let running = source == Phase::Running;
                let mut typed = State {
                    lifecycle_phase: source,
                    current_run_id: running.then(|| RunId("run".into())),
                    pre_run_phase: running.then_some(PreRunPhase::Idle),
                    op_statuses: BTreeMap::from([(PEER.into(), Status::Running)]),
                    op_progress_counts: BTreeMap::from([(PEER.into(), 17)]),
                    active_op_count: if open { 2 } else { 1 },
                    op_left_at_owner_reload: marks.iter().map(|id| String::from(*id)).collect(),
                    ..State::default()
                };
                let mut statuses = BTreeMap::from([(
                    KernelValue::String(PEER.into()),
                    named_variant("OperationStatus", "Running"),
                )]);
                if let Some(value) = status {
                    typed.op_statuses.insert(TARGET.into(), value);
                    statuses.insert(
                        KernelValue::String(TARGET.into()),
                        named_variant("OperationStatus", label),
                    );
                }
                let mut state = initial.clone();
                state.phase = phase(name);
                state
                    .fields
                    .insert(field("op_statuses"), KernelValue::Map(statuses));
                state.fields.insert(
                    field("op_progress_counts"),
                    KernelValue::Map(BTreeMap::from([(
                        KernelValue::String(PEER.into()),
                        KernelValue::U64(17),
                    )])),
                );
                state.fields.insert(
                    field("active_op_count"),
                    KernelValue::U64(typed.active_op_count),
                );
                state
                    .fields
                    .insert(marker.clone(), set(&typed.op_left_at_owner_reload));
                if running {
                    state.fields.insert(
                        field("current_run_id"),
                        option_some(named_string("RunId", "run")),
                    );
                    state.fields.insert(
                        field("pre_run_phase"),
                        option_some(named_variant("PreRunPhase", "Idle")),
                    );
                }
                let mut authority =
                    Authority::recover_from_state(typed.clone()).expect("valid recovered state");
                let mut expected = state.clone();
                if allow {
                    typed.op_left_at_owner_reload.insert(TARGET.into());
                    expected
                        .fields
                        .insert(marker.clone(), set(&typed.op_left_at_owner_reload));
                }

                for attempt in 1..=2 {
                    let case = format!("{name}, {label}, marks {marks:?}, attempt {attempt}");
                    let interpreted = kernel.transition(&state, &request);
                    let native = Mutator::apply(&mut authority, record.clone());
                    if allow {
                        accepted += 1;
                        let outcome = interpreted.unwrap_or_else(|e| panic!("{case}: {e}"));
                        assert_eq!(
                            outcome.transition,
                            transition(&format!("RecordOperationLeftAtOwnerReload{name}")),
                            "{case}"
                        );
                        assert!(outcome.effects.is_empty(), "{case}");
                        state = outcome.next_state;
                        let applied = native.unwrap_or_else(|e| panic!("{case}: {e}"));
                        assert_eq!(
                            (applied.from_phase, applied.to_phase),
                            (source, source),
                            "{case}"
                        );
                        assert!(applied.effects().is_empty(), "{case}");
                    } else {
                        refused += 1;
                        assert_eq!(
                            interpreted,
                            Err(TransitionRefusal::NoMatchingTransition {
                                machine: machine.clone(),
                                phase: phase(name),
                                trigger: RouteVariantId::Input(request.variant.clone()),
                            }),
                            "{case}"
                        );
                        assert_eq!(
                            native,
                            Err(Error::GuardRejected {
                                phase: source,
                                trigger: Trigger::Input(record.variant())
                            }),
                            "{case}"
                        );
                    }
                    assert_eq!(state, expected, "{case}");
                    assert!(authority.state() == &typed, "{case}");
                }
            }
        }
    }
    assert_eq!((accepted, refused), (120, 496));
}

/// Destroy in every live phase, for every runtime binding the state
/// invariants admit (a fence without a runtime id is not a state). A destroyed
/// runtime is announced with its id and its fence. With either absent there
/// is no runtime to name: the registration is still destroyed and nothing is
/// announced. The typed authority and this kernel must give every cell the
/// same answer. The rows set the phase and the binding directly: they check
/// dispatch, not reachability.
#[test]
fn meerkat_destroy_announces_a_runtime_only_with_its_id_and_fence() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority, MeerkatMachineEffect,
        MeerkatMachineInput, MeerkatMachineMutator, MeerkatMachineState,
        MeerkatMachineTransitionError, MeerkatPhase, PreRunPhase, RunId, SessionId,
    };

    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut failures = Vec::new();
    let mut checked = 0;
    for (phase_name, typed_phase) in [
        ("Initializing", MeerkatPhase::Initializing),
        ("Idle", MeerkatPhase::Idle),
        ("Attached", MeerkatPhase::Attached),
        ("Running", MeerkatPhase::Running),
        ("Retired", MeerkatPhase::Retired),
        ("Stopped", MeerkatPhase::Stopped),
    ] {
        for (binding, has_id, has_fence) in [
            ("no binding", false, false),
            ("runtime id without fence", true, false),
            ("runtime id and fence", true, true),
        ] {
            checked += 1;
            let running = phase_name == "Running";
            let mut state = kernel.initial_state().expect("initial state");
            state.phase = phase(phase_name);
            if running {
                // A run in flight always carries the phase it started from.
                state.fields.insert(
                    field("current_run_id"),
                    option_some(named_string("RunId", "run")),
                );
                state.fields.insert(
                    field("pre_run_phase"),
                    option_some(named_variant("PreRunPhase", "Idle")),
                );
            }
            if has_id {
                state.fields.insert(
                    field("active_runtime_id"),
                    option_some(named_string("AgentRuntimeId", "runtime")),
                );
                // A bound runtime id always carries its generation.
                state.fields.insert(
                    field("active_runtime_generation"),
                    option_some(named_u64("Generation", 0)),
                );
            }
            if has_fence {
                state.fields.insert(
                    field("active_fence_token"),
                    option_some(named_u64("FenceToken", 7)),
                );
            }
            let typed = MeerkatMachineState {
                lifecycle_phase: typed_phase,
                current_run_id: running.then(|| RunId("run".into())),
                pre_run_phase: running.then_some(PreRunPhase::Idle),
                active_runtime_id: has_id.then(|| AgentRuntimeId("runtime".into())),
                active_runtime_generation: has_id.then_some(Generation(0)),
                active_fence_token: has_fence.then_some(FenceToken(7)),
                ..MeerkatMachineState::default()
            };

            // (arm, announces the destroyed runtime); None = Destroy refused.
            let expected = match (phase_name, has_id && has_fence) {
                ("Initializing", true) => Some(("DestroyInitializing", true)),
                ("Initializing", false) => None,
                (_, true) => Some(("Destroy", true)),
                (_, false) => Some(("DestroyUnbound", false)),
            };

            let kernel_answer = kernel.transition(
                &state,
                &KernelInput {
                    variant: input("Destroy"),
                    fields: BTreeMap::from([(
                        field("session_id"),
                        named_string("SessionId", "session"),
                    )]),
                },
            );
            let kernel_agrees = match (&expected, &kernel_answer) {
                (Some((arm, announces)), Ok(outcome)) => {
                    let announced = if *announces {
                        vec![KernelEffect {
                            variant: effect("RuntimeDestroyed"),
                            fields: BTreeMap::from([
                                (
                                    field("agent_runtime_id"),
                                    named_string("AgentRuntimeId", "runtime"),
                                ),
                                (field("fence_token"), named_u64("FenceToken", 7)),
                            ]),
                        }]
                    } else {
                        Vec::new()
                    };
                    outcome.transition == transition(arm)
                        && outcome.next_state.phase == phase("Destroyed")
                        && outcome.effects == announced
                        && ["active_runtime_id", "active_fence_token"]
                            .into_iter()
                            .all(|name| {
                                outcome.next_state.fields.get(&field(name))
                                    == state.fields.get(&field(name))
                            })
                }
                (None, Err(TransitionRefusal::NoMatchingTransition { .. })) => true,
                _ => false,
            };
            let kernel_summary = match &kernel_answer {
                Ok(outcome) => format!(
                    "{} to {} emitting {:?}",
                    outcome.transition, outcome.next_state.phase, outcome.effects
                ),
                Err(refusal) => format!("refused: {refusal}"),
            };

            let mut authority = MeerkatMachineAuthority::recover_from_state(typed.clone())
                .expect("the cell satisfies the state invariants");
            let typed_answer = MeerkatMachineMutator::apply(
                &mut authority,
                MeerkatMachineInput::Destroy {
                    session_id: SessionId("session".into()),
                },
            );
            let typed_agrees = match (&expected, &typed_answer) {
                (Some((_, announces)), Ok(applied)) => {
                    let announced = if *announces {
                        vec![MeerkatMachineEffect::RuntimeDestroyed {
                            agent_runtime_id: AgentRuntimeId("runtime".into()),
                            fence_token: FenceToken(7),
                        }]
                    } else {
                        Vec::new()
                    };
                    applied.to_phase == MeerkatPhase::Destroyed
                        && applied.effects() == announced.as_slice()
                        && authority.state().active_runtime_id == typed.active_runtime_id
                        && authority.state().active_fence_token == typed.active_fence_token
                }
                (None, Err(MeerkatMachineTransitionError::GuardRejected { .. })) => {
                    authority.state() == &typed
                }
                _ => false,
            };
            let typed_summary = match &typed_answer {
                Ok(applied) => format!("{:?} emitting {:?}", applied.to_phase, applied.effects()),
                Err(refusal) => format!("refused: {refusal}"),
            };

            if !(kernel_agrees && typed_agrees) {
                failures.push(format!(
                    "{phase_name}, {binding}: expected {expected:?}\n    kernel: {kernel_summary}\n    typed authority: {typed_summary}"
                ));
            }
        }
    }
    assert_eq!(checked, 18);
    assert!(
        failures.is_empty(),
        "Destroy must announce a runtime only when it holds both its id and its fence, and both executors must agree:\n{}",
        failures.join("\n")
    );
}

/// Keep the old dispatch priority while requiring one enabled arm. TLC
/// independently reaches each phase through real lifecycle transitions.
#[test]
fn image_terminal_classification_is_exclusive_and_preserves_dispatch_priority() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
        MeerkatMachineEffect as Effect, MeerkatMachineInput as Input,
        MeerkatMachineMutator as Mutator, MeerkatMachineSignal as Signal,
        RoutingImagePlanDenialReason as Denial, RoutingImageProviderErrorCode as Code,
        RoutingImageTerminal as Terminal, RoutingImageTerminalObservation as Observation,
        RoutingProviderTextDisposition as Text, RunId, SessionId, SessionResidencyOwner,
    };

    fn seeded(phase_name: &str, recorded: bool) -> Authority {
        let mut authority = Authority::new();
        authority
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        if phase_name != "Idle" {
            authority
                .apply(Input::RegisterSession {
                    session_id: SessionId("session".into()),
                    runtime_epoch_id: None,
                    initial_run_start_holds: Default::default(),
                })
                .expect("register");
            authority
                .apply(Input::PrepareBindings {
                    agent_runtime_id: AgentRuntimeId("runtime".into()),
                    fence_token: FenceToken(1),
                    generation: Some(Generation(1)),
                    runtime_epoch_id: None,
                    session_id: SessionId("session".into()),
                    residency_owner: SessionResidencyOwner::Session,
                })
                .expect("attach");
        }
        if phase_name == "Running" {
            authority
                .apply(Input::Prepare {
                    session_id: SessionId("session".into()),
                    run_id: RunId("run".into()),
                })
                .expect("prepare run");
        }
        if recorded {
            authority
                .apply(Input::DenyImageOperationPlan {
                    operation_id: "image".into(),
                    reason: Denial::UnsupportedTarget,
                    terminal_payload: "payload".into(),
                })
                .expect("record an operation");
        }
        authority
    }

    // This is the pre-fix first-match order. In particular, HTTP 499 plus a
    // deadline remains Timeout; HTTP 408 plus a safety/refusal code remains
    // Timeout; other HTTP 499 responses remain Cancelled. Include raw DSL
    // native-error/status combinations even though the runtime supplies no
    // HTTP status for a native error, so the guard repair changes no outcome.
    fn previous_outcome(
        observation: Observation,
        status: Option<u64>,
        code: Code,
    ) -> Option<(&'static str, Terminal)> {
        match observation {
            Observation::Generated => Some(("Generated", Terminal::Generated)),
            Observation::EmptyResult => Some(("Empty", Terminal::EmptyResult)),
            Observation::ExecutionFailed | Observation::BlobCommitFailed => {
                Some(("MechanicalFailure", Terminal::Failed))
            }
            Observation::ProviderHttpError | Observation::ProviderNativeError => {
                if matches!(status, Some(408 | 504)) || code == Code::GeminiDeadlineExceeded {
                    Some(("Timeout", Terminal::Timeout))
                } else if observation == Observation::ProviderHttpError && status == Some(499) {
                    Some(("Cancelled", Terminal::Cancelled))
                } else if matches!(code, Code::OpenAiContentFilter | Code::GeminiSafety) {
                    Some(("SafetyFiltered", Terminal::SafetyFiltered))
                } else if matches!(code, Code::OpenAiModelRefusal | Code::GeminiModelRefusal) {
                    Some(("Refused", Terminal::RefusedByProvider))
                } else if status != Some(499) {
                    Some(("ProviderFailed", Terminal::Failed))
                } else {
                    None
                }
            }
        }
    }

    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut checked = 0;
    for phase_name in ["Idle", "Attached", "Running"] {
        for recorded in [false, true] {
            let mut state = kernel.initial_state().expect("initial state");
            state.phase = phase(phase_name);
            if recorded {
                state.fields.insert(
                    field("model_routing_image_operation_phases"),
                    KernelValue::Map(BTreeMap::from([(
                        KernelValue::String("image".into()),
                        named_variant("RoutingImageOperationPhase", "Terminal"),
                    )])),
                );
            }
            for observation in [
                Observation::Generated,
                Observation::EmptyResult,
                Observation::ExecutionFailed,
                Observation::BlobCommitFailed,
                Observation::ProviderHttpError,
                Observation::ProviderNativeError,
            ] {
                for status in [
                    None,
                    Some(0),
                    Some(200),
                    Some(408),
                    Some(499),
                    Some(504),
                    Some(u64::MAX),
                ] {
                    for code in [
                        Code::Unknown,
                        Code::OpenAiContentFilter,
                        Code::GeminiSafety,
                        Code::OpenAiModelRefusal,
                        Code::GeminiModelRefusal,
                        Code::GeminiDeadlineExceeded,
                    ] {
                        for text in [Text::NotEmitted, Text::Captured, Text::EmittedButNotStored] {
                            checked += 1;
                            let expected = recorded
                                .then(|| previous_outcome(observation, status, code))
                                .flatten();
                            let result = kernel.transition(
                                &state,
                                &KernelInput {
                                    variant: input("ClassifyImageOperationTerminal"),
                                    fields: BTreeMap::from([
                                        (
                                            field("operation_id"),
                                            KernelValue::String("image".into()),
                                        ),
                                        (
                                            field("observation"),
                                            named_variant(
                                                "RoutingImageTerminalObservation",
                                                &format!("{observation:?}"),
                                            ),
                                        ),
                                        (
                                            field("http_status_code"),
                                            status.map_or(KernelValue::None, |s| {
                                                option_some(KernelValue::U64(s))
                                            }),
                                        ),
                                        (
                                            field("error_code"),
                                            named_variant(
                                                "RoutingImageProviderErrorCode",
                                                &format!("{code:?}"),
                                            ),
                                        ),
                                        (
                                            field("provider_text"),
                                            named_variant(
                                                "RoutingProviderTextDisposition",
                                                &format!("{text:?}"),
                                            ),
                                        ),
                                    ]),
                                },
                            );
                            let mut authority = seeded(phase_name, recorded);
                            let before = authority.state().clone();
                            let native = authority.apply(Input::ClassifyImageOperationTerminal {
                                operation_id: "image".into(),
                                observation,
                                http_status_code: status,
                                error_code: code,
                                provider_text: text,
                            });
                            if let Some((family, terminal)) = expected {
                                let result =
                                    result.expect("the classifier enables exactly one arm");
                                assert_eq!(
                                    result.transition,
                                    transition(&format!(
                                        "ClassifyImageOperationTerminal{family}{phase_name}"
                                    ))
                                );
                                assert_eq!(
                                    result.effects,
                                    vec![KernelEffect {
                                        variant: effect("ImageOperationTerminalClassified"),
                                        fields: BTreeMap::from([
                                            (
                                                field("operation_id"),
                                                KernelValue::String("image".into())
                                            ),
                                            (
                                                field("terminal"),
                                                named_variant(
                                                    "RoutingImageTerminal",
                                                    &format!("{terminal:?}")
                                                )
                                            ),
                                            (
                                                field("provider_text"),
                                                named_variant(
                                                    "RoutingProviderTextDisposition",
                                                    &format!("{text:?}")
                                                )
                                            ),
                                        ]),
                                    }]
                                );
                                let native =
                                    native.expect("native classifier keeps the prior outcome");
                                assert!(
                                    matches!(native.effects(), [Effect::ImageOperationTerminalClassified {
                                    operation_id, terminal: actual, provider_text,
                                }] if operation_id == "image" && *actual == terminal && *provider_text == text)
                                );
                            } else {
                                assert!(
                                    matches!(
                                        result,
                                        Err(TransitionRefusal::NoMatchingTransition { .. })
                                    ),
                                    "{result:?}"
                                );
                                assert!(
                                    native.is_err(),
                                    "previously refused input became accepted"
                                );
                                assert_eq!(authority.state(), &before);
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 4536);
}

/// A finite switch turn names its request in both of its notices: when the
/// override is activated, and when its last turn is consumed and the baseline
/// is restored. The typed authority and this kernel are driven through the
/// real inputs (a baseline, the request, one admitted assistant turn for each
/// turn of the switch and one more that restores), for a switch of one turn
/// and of two. A second request follows each: it must name itself in both
/// notices, not the request before it.
#[test]
fn meerkat_consumed_finite_switch_turn_names_its_request_when_restored() {
    use std::collections::BTreeSet;

    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator as Mutator,
        MeerkatMachineSignal as Signal, SessionId, TargetReasoningEffortVerdict,
    };

    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// A finite switch of this many turns is requested under this id.
        Request(&'static str, u64),
        /// The assistant turn that activates the pending switch.
        Activate(&'static str, u64),
        /// An assistant turn that only counts one turn down.
        CountDown,
        /// The assistant turn after the last one: the baseline is restored.
        Restore(&'static str),
    }

    fn typed(step: Step) -> Input {
        match step {
            Step::Request(request_id, turns) => Input::RequestFiniteSwitchTurn {
                request_id: request_id.into(),
                target_model: "target".into(),
                turns,
                target_realtime_capable: false,
                requires_approval: false,
                approval_available: false,
                approval_denied: false,
                approval_reason: None,
                realtime_detach_allowed: false,
                target_carries_transcript: true,
                target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
                inspected_current_identity: None,
            },
            Step::Activate(..) | Step::CountDown | Step::Restore(_) => {
                Input::AdmitModelRoutingAssistantTurn
            }
        }
    }

    fn oracle(step: Step) -> KernelInput {
        let (variant, fields) = match step {
            Step::Request(request_id, turns) => (
                "RequestFiniteSwitchTurn",
                vec![
                    ("request_id", KernelValue::String(request_id.into())),
                    ("target_model", KernelValue::String("target".into())),
                    ("turns", KernelValue::U64(turns)),
                    ("target_realtime_capable", KernelValue::Bool(false)),
                    ("requires_approval", KernelValue::Bool(false)),
                    ("approval_available", KernelValue::Bool(false)),
                    ("approval_denied", KernelValue::Bool(false)),
                    ("approval_reason", KernelValue::None),
                    ("realtime_detach_allowed", KernelValue::Bool(false)),
                    ("target_carries_transcript", KernelValue::Bool(true)),
                    (
                        "target_reasoning_effort",
                        option_some(named_variant(
                            "TargetReasoningEffortVerdict",
                            "NoHeldEffort",
                        )),
                    ),
                    ("inspected_current_identity", KernelValue::None),
                ],
            ),
            Step::Activate(..) | Step::CountDown | Step::Restore(_) => {
                ("AdmitModelRoutingAssistantTurn", Vec::new())
            }
        };
        KernelInput {
            variant: input(variant),
            fields: fields
                .into_iter()
                .map(|(name, value)| (field(name), value))
                .collect(),
        }
    }

    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut failures = Vec::new();
    for turns in [1_u64, 2] {
        let mut script = vec![
            Step::Request("first", turns),
            Step::Activate("first", turns),
        ];
        script.extend((1..turns).map(|_| Step::CountDown));
        script.extend([
            Step::Restore("first"),
            Step::Request("second", 1),
            Step::Activate("second", 1),
            Step::Restore("second"),
        ]);

        // The typed authority.
        let mut authority = Authority::new();
        authority
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        authority
            .apply(Input::RegisterSession {
                session_id: SessionId("session".into()),
                runtime_epoch_id: None,
                initial_run_start_holds: Default::default(),
            })
            .expect("register");
        authority
            .apply(Input::SetModelRoutingBaseline {
                baseline_model: "baseline".into(),
                realtime_capable: false,
            })
            .expect("baseline");
        for (index, &step) in script.iter().enumerate() {
            let applied = match authority.apply(typed(step)) {
                Ok(applied) => applied,
                Err(refusal) => {
                    failures.push(format!(
                        "{turns} turns, typed authority, step {index} {step:?}: refused: {refusal}"
                    ));
                    break;
                }
            };
            let agrees = match (step, applied.effects()) {
                (Step::Request(..) | Step::CountDown, []) => true,
                (
                    Step::Activate(expected, expected_turns),
                    [
                        Effect::SwitchTurnFiniteOverrideActivated {
                            request_id,
                            target_model,
                            turns_remaining,
                        },
                        Effect::ModelRoutingStatusChanged { .. },
                    ],
                ) => {
                    request_id.as_str() == expected
                        && target_model.as_str() == "target"
                        && *turns_remaining == expected_turns
                }
                (
                    Step::Restore(expected),
                    [
                        Effect::SwitchTurnFiniteOverrideRestored { request_id },
                        Effect::ModelRoutingStatusChanged { .. },
                    ],
                ) => request_id.as_str() == expected,
                _ => false,
            };
            if !agrees {
                failures.push(format!(
                    "{turns} turns, typed authority, step {index} {step:?}: emitted {:?}",
                    applied.effects()
                ));
            }
        }

        // The kernel interpreter.
        let mut state = kernel
            .transition_signal(
                &kernel.initial_state().expect("oracle state"),
                &KernelSignal {
                    variant: signal("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("oracle initialize")
            .next_state;
        for (name, fields) in [
            (
                "RegisterSession",
                vec![
                    ("session_id", named_string("SessionId", "session")),
                    ("runtime_epoch_id", KernelValue::None),
                    ("initial_run_start_holds", KernelValue::Set(BTreeSet::new())),
                ],
            ),
            (
                "SetModelRoutingBaseline",
                vec![
                    ("baseline_model", KernelValue::String("baseline".into())),
                    ("realtime_capable", KernelValue::Bool(false)),
                ],
            ),
        ] {
            state = kernel
                .transition(
                    &state,
                    &KernelInput {
                        variant: input(name),
                        fields: fields
                            .into_iter()
                            .map(|(slug, value)| (field(slug), value))
                            .collect(),
                    },
                )
                .unwrap_or_else(|refusal| panic!("oracle {name} refused: {refusal}"))
                .next_state;
        }
        for (index, &step) in script.iter().enumerate() {
            let outcome = match kernel.transition(&state, &oracle(step)) {
                Ok(outcome) => outcome,
                Err(refusal) => {
                    failures.push(format!(
                        "{turns} turns, kernel, step {index} {step:?}: refused: {refusal}"
                    ));
                    break;
                }
            };
            let names = |emitted: &KernelEffect, variant: &str, request_id: &str| {
                emitted.variant == effect(variant)
                    && emitted.fields.get(&field("request_id"))
                        == Some(&KernelValue::String(request_id.into()))
            };
            let agrees = match (step, outcome.effects.as_slice()) {
                (Step::Request(..), []) => {
                    outcome.transition == transition("RequestFiniteSwitchTurnAcceptedIdle")
                }
                (Step::CountDown, []) => {
                    outcome.transition == transition("DecrementFiniteSwitchTurnIdle")
                }
                (Step::Activate(expected, expected_turns), [activated, changed]) => {
                    outcome.transition == transition("AdmitPendingFiniteSwitchTurnIdle")
                        && names(activated, "SwitchTurnFiniteOverrideActivated", expected)
                        && activated.fields.get(&field("turns_remaining"))
                            == Some(&KernelValue::U64(expected_turns))
                        && changed.variant == effect("ModelRoutingStatusChanged")
                }
                (Step::Restore(expected), [restored, changed]) => {
                    outcome.transition == transition("RestoreConsumedFiniteSwitchTurnIdle")
                        && names(restored, "SwitchTurnFiniteOverrideRestored", expected)
                        && changed.variant == effect("ModelRoutingStatusChanged")
                }
                _ => false,
            };
            if !agrees {
                failures.push(format!(
                    "{turns} turns, kernel, step {index} {step:?}: {} emitting {:?}",
                    outcome.transition, outcome.effects
                ));
            }
            state = outcome.next_state;
        }
    }
    assert!(
        failures.is_empty(),
        "a finite switch turn must name its request when it is activated and when it is \
         restored, in both executors:\n{}",
        failures.join("\n")
    );
}

/// The restore arm leaves the consumed request's id in the State, where an
/// earlier definition cleared it. Nothing follows from the kept id, in the
/// typed authority and in this kernel alike:
///
/// - An assistant turn with no switch pending and none in force enables no
///   arm. Nothing is restored a second time, nothing is emitted, and the
///   State stays as it was.
/// - A State in which the id is absent after a consumed switch, as the
///   earlier definition left it, takes a new switch through its activation
///   and its restore exactly as the State with the kept id does: both name
///   the new request, and both end in the same State.
#[test]
fn meerkat_kept_finite_switch_request_id_enables_nothing() {
    use std::collections::BTreeSet;

    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator as Mutator,
        MeerkatMachineSignal as Signal, SessionId, TargetReasoningEffortVerdict,
    };

    const KEPT: &str = "the State that keeps the consumed request's id";
    const ABSENT: &str = "the State an earlier definition left, the id absent";

    /// A finite switch of one turn under this id.
    fn request(request_id: &str) -> Input {
        Input::RequestFiniteSwitchTurn {
            request_id: request_id.into(),
            target_model: "target".into(),
            turns: 1,
            target_realtime_capable: false,
            requires_approval: false,
            approval_available: false,
            approval_denied: false,
            approval_reason: None,
            realtime_detach_allowed: false,
            target_carries_transcript: true,
            target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
            inspected_current_identity: None,
        }
    }

    fn oracle_input(variant: &str, fields: Vec<(&str, KernelValue)>) -> KernelInput {
        KernelInput {
            variant: input(variant),
            fields: fields
                .into_iter()
                .map(|(name, value)| (field(name), value))
                .collect(),
        }
    }

    fn oracle_request(request_id: &str) -> KernelInput {
        oracle_input(
            "RequestFiniteSwitchTurn",
            vec![
                ("request_id", KernelValue::String(request_id.into())),
                ("target_model", KernelValue::String("target".into())),
                ("turns", KernelValue::U64(1)),
                ("target_realtime_capable", KernelValue::Bool(false)),
                ("requires_approval", KernelValue::Bool(false)),
                ("approval_available", KernelValue::Bool(false)),
                ("approval_denied", KernelValue::Bool(false)),
                ("approval_reason", KernelValue::None),
                ("realtime_detach_allowed", KernelValue::Bool(false)),
                ("target_carries_transcript", KernelValue::Bool(true)),
                (
                    "target_reasoning_effort",
                    option_some(named_variant(
                        "TargetReasoningEffortVerdict",
                        "NoHeldEffort",
                    )),
                ),
                ("inspected_current_identity", KernelValue::None),
            ],
        )
    }

    fn oracle_turn() -> KernelInput {
        oracle_input("AdmitModelRoutingAssistantTurn", Vec::new())
    }

    // The typed authority: one switch of one turn, requested, activated and
    // restored.
    let mut authority = Authority::new();
    authority
        .apply_signal(Signal::Initialize)
        .expect("initialize");
    authority
        .apply(Input::RegisterSession {
            session_id: SessionId("session".into()),
            runtime_epoch_id: None,
            initial_run_start_holds: Default::default(),
        })
        .expect("register");
    authority
        .apply(Input::SetModelRoutingBaseline {
            baseline_model: "baseline".into(),
            realtime_capable: false,
        })
        .expect("baseline");
    for step in [
        request("first"),
        Input::AdmitModelRoutingAssistantTurn,
        Input::AdmitModelRoutingAssistantTurn,
    ] {
        authority
            .apply(step)
            .expect("the first switch runs to its restore");
    }
    let consumed = authority.state().clone();
    assert_eq!(consumed.model_routing_turn_override_id, None);
    assert_eq!(
        consumed.model_routing_turn_request_id.as_deref(),
        Some("first"),
        "the State keeps the id its restore effect named"
    );

    let ordinary = authority.apply(Input::AdmitModelRoutingAssistantTurn);
    assert!(
        ordinary.is_err(),
        "typed authority: an assistant turn with nothing pending and nothing in force enables \
         no arm, whatever id is kept: {:?}",
        ordinary.as_ref().map(|applied| applied.effects())
    );
    assert_eq!(
        authority.state(),
        &consumed,
        "typed authority: the refused turn changes nothing"
    );

    let mut absent = consumed.clone();
    absent.model_routing_turn_request_id = None;
    let mut typed_ends = Vec::new();
    // Each whole State is boxed: the pair is no large array on the stack.
    for (label, start) in [(KEPT, Box::new(consumed)), (ABSENT, Box::new(absent))] {
        let mut authority = Authority::recover_from_state(*start)
            .unwrap_or_else(|error| panic!("typed authority, {label}: it loads: {error:?}"));
        authority
            .apply(request("second"))
            .unwrap_or_else(|refusal| panic!("typed authority, {label}: request: {refusal}"));
        let activated = authority
            .apply(Input::AdmitModelRoutingAssistantTurn)
            .unwrap_or_else(|refusal| panic!("typed authority, {label}: activate: {refusal}"));
        assert!(
            matches!(
                activated.effects(),
                [
                    Effect::SwitchTurnFiniteOverrideActivated { request_id, .. },
                    Effect::ModelRoutingStatusChanged { .. },
                ] if request_id.as_str() == "second"
            ),
            "typed authority, {label}: the activation names the new request: {:?}",
            activated.effects()
        );
        let restored = authority
            .apply(Input::AdmitModelRoutingAssistantTurn)
            .unwrap_or_else(|refusal| panic!("typed authority, {label}: restore: {refusal}"));
        assert!(
            matches!(
                restored.effects(),
                [
                    Effect::SwitchTurnFiniteOverrideRestored { request_id },
                    Effect::ModelRoutingStatusChanged { .. },
                ] if request_id.as_str() == "second"
            ),
            "typed authority, {label}: the restore names the new request: {:?}",
            restored.effects()
        );
        typed_ends.push(authority.state().clone());
    }
    assert_eq!(
        typed_ends[0], typed_ends[1],
        "typed authority: both States end the same"
    );

    // The kernel interpreter, through the same inputs.
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut state = kernel
        .transition_signal(
            &kernel.initial_state().expect("oracle state"),
            &KernelSignal {
                variant: signal("Initialize"),
                fields: BTreeMap::new(),
            },
        )
        .expect("oracle initialize")
        .next_state;
    for step in [
        oracle_input(
            "RegisterSession",
            vec![
                ("session_id", named_string("SessionId", "session")),
                ("runtime_epoch_id", KernelValue::None),
                ("initial_run_start_holds", KernelValue::Set(BTreeSet::new())),
            ],
        ),
        oracle_input(
            "SetModelRoutingBaseline",
            vec![
                ("baseline_model", KernelValue::String("baseline".into())),
                ("realtime_capable", KernelValue::Bool(false)),
            ],
        ),
        oracle_request("first"),
        oracle_turn(),
        oracle_turn(),
    ] {
        state = kernel
            .transition(&state, &step)
            .unwrap_or_else(|refusal| {
                panic!("kernel: the first switch runs to its restore: {refusal}")
            })
            .next_state;
    }
    let request_id = field("model_routing_turn_request_id");
    assert_eq!(
        state.fields.get(&field("model_routing_turn_override_id")),
        Some(&KernelValue::None)
    );
    assert_eq!(
        state.fields.get(&request_id),
        Some(&option_some(KernelValue::String("first".into()))),
        "kernel: the State keeps the id its restore effect named"
    );

    let ordinary = kernel.transition(&state, &oracle_turn());
    assert!(
        matches!(
            ordinary,
            Err(TransitionRefusal::NoMatchingTransition { .. })
        ),
        "kernel: an assistant turn with nothing pending and nothing in force enables no arm, \
         whatever id is kept: {ordinary:?}"
    );

    let mut absent = state.clone();
    absent.fields.insert(request_id, KernelValue::None);
    let mut oracle_ends = Vec::new();
    for (label, start) in [(KEPT, state), (ABSENT, absent)] {
        let requested = kernel
            .transition(&start, &oracle_request("second"))
            .unwrap_or_else(|refusal| panic!("kernel, {label}: request: {refusal}"));
        let activated = kernel
            .transition(&requested.next_state, &oracle_turn())
            .unwrap_or_else(|refusal| panic!("kernel, {label}: activate: {refusal}"));
        let restored = kernel
            .transition(&activated.next_state, &oracle_turn())
            .unwrap_or_else(|refusal| panic!("kernel, {label}: restore: {refusal}"));
        for (outcome, arm, notice) in [
            (
                &activated,
                "AdmitPendingFiniteSwitchTurnIdle",
                "SwitchTurnFiniteOverrideActivated",
            ),
            (
                &restored,
                "RestoreConsumedFiniteSwitchTurnIdle",
                "SwitchTurnFiniteOverrideRestored",
            ),
        ] {
            let named = outcome.effects.first().is_some_and(|emitted| {
                emitted.variant == effect(notice)
                    && emitted.fields.get(&field("request_id"))
                        == Some(&KernelValue::String("second".into()))
            });
            assert!(
                outcome.transition == transition(arm) && named,
                "kernel, {label}: {arm} names the new request: {} emitting {:?}",
                outcome.transition,
                outcome.effects
            );
        }
        oracle_ends.push(restored.next_state);
    }
    assert_eq!(
        oracle_ends[0], oracle_ends[1],
        "kernel: both States end the same"
    );
}

/// The released 0.9.21 dispatcher gave a nested operation's scoped conflict
/// priority over either approval refusal. Preserve that answer while making
/// the guards exclusive, including raw DSL inputs the runtime normally omits.
#[test]
fn image_admission_is_exclusive_and_preserves_dispatch_priority() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
        MeerkatMachineEffect as Effect, MeerkatMachineInput as Input,
        MeerkatMachineMutator as Mutator, MeerkatMachineSignal as Signal,
        RoutingDenialReason as Denial, RoutingImageApprovalReason as Reason, RunId, SessionId,
        SessionResidencyOwner,
    };

    #[allow(
        clippy::too_many_arguments,
        reason = "Exercise each admission input independently"
    )]
    fn request(
        id: &str,
        required: bool,
        available: bool,
        denied: bool,
        reason: Option<Reason>,
        scoped: bool,
        detach: bool,
        realtime: bool,
    ) -> Input {
        Input::BeginImageOperation {
            operation_id: id.into(),
            target_model: "image-model".into(),
            target_realtime_capable: realtime,
            requires_approval: required,
            approval_available: available,
            approval_denied: denied,
            approval_reason: reason,
            realtime_detach_allowed: detach,
            requires_scoped_override: scoped,
        }
    }

    fn seeded(phase_name: &str, baseline: bool, active: bool) -> Authority {
        let mut authority = Authority::new();
        authority
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        authority
            .apply(Input::RegisterSession {
                session_id: SessionId("session".into()),
                runtime_epoch_id: None,
                initial_run_start_holds: Default::default(),
            })
            .expect("register");
        if baseline {
            authority
                .apply(Input::SetModelRoutingBaseline {
                    baseline_model: "baseline".into(),
                    realtime_capable: false,
                })
                .expect("baseline");
        }
        if active {
            authority
                .apply(request(
                    "active", false, true, false, None, true, false, false,
                ))
                .expect("begin outer image");
            authority
                .apply(Input::ActivateImageOperationOverride {
                    operation_id: "active".into(),
                    target_model: "image-model".into(),
                    target_realtime_capable: false,
                })
                .expect("activate outer image");
        }
        if phase_name != "Idle" {
            authority
                .apply(Input::PrepareBindings {
                    agent_runtime_id: AgentRuntimeId("runtime".into()),
                    fence_token: FenceToken(1),
                    generation: Some(Generation(1)),
                    runtime_epoch_id: None,
                    session_id: SessionId("session".into()),
                    residency_owner: SessionResidencyOwner::Session,
                })
                .expect("attach");
        }
        if phase_name == "Running" {
            authority
                .apply(Input::Prepare {
                    session_id: SessionId("session".into()),
                    run_id: RunId("run".into()),
                })
                .expect("prepare");
        }
        authority
    }

    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut checked = 0;
    for phase_name in ["Idle", "Attached", "Running"] {
        // An active override needs a previously accepted plan and baseline.
        for (baseline, active) in [(false, false), (true, false), (true, true)] {
            for required in [false, true] {
                for available in [false, true] {
                    for denied in [false, true] {
                        for reason in [None, Some(Reason::SafetyHold)] {
                            for scoped in [false, true] {
                                for detach in [false, true] {
                                    for realtime in [false, true] {
                                        checked += 1;
                                        let expected = if active {
                                            Some((
                                                "ScopedConflict",
                                                Some(Denial::ScopedOverrideConflict),
                                            ))
                                        } else if required && !available {
                                            Some((
                                                "ApprovalUnavailable",
                                                Some(Denial::ApprovalRequiredButUnavailable),
                                            ))
                                        } else if required
                                            && available
                                            && denied
                                            && reason.is_some()
                                        {
                                            Some((
                                                "ApprovalDenied",
                                                Some(Denial::DeniedDuringApproval),
                                            ))
                                        } else if baseline && (!required || (available && !denied))
                                        {
                                            Some(("Accepted", None))
                                        } else {
                                            None
                                        };
                                        let mut state =
                                            kernel.initial_state().expect("initial oracle");
                                        state.phase = phase(phase_name);
                                        if baseline {
                                            state.fields.insert(
                                                field("model_routing_baseline_model"),
                                                option_some(KernelValue::String("baseline".into())),
                                            );
                                        }
                                        if active {
                                            state.fields.insert(
                                                field("model_routing_operation_override_id"),
                                                option_some(KernelValue::String("active".into())),
                                            );
                                        }
                                        let result = kernel.transition(
                                            &state,
                                            &KernelInput {
                                                variant: input("BeginImageOperation"),
                                                fields: BTreeMap::from([
                                                    (
                                                        field("operation_id"),
                                                        KernelValue::String("probe".into()),
                                                    ),
                                                    (
                                                        field("target_model"),
                                                        KernelValue::String("image-model".into()),
                                                    ),
                                                    (
                                                        field("target_realtime_capable"),
                                                        KernelValue::Bool(realtime),
                                                    ),
                                                    (
                                                        field("requires_approval"),
                                                        KernelValue::Bool(required),
                                                    ),
                                                    (
                                                        field("approval_available"),
                                                        KernelValue::Bool(available),
                                                    ),
                                                    (
                                                        field("approval_denied"),
                                                        KernelValue::Bool(denied),
                                                    ),
                                                    (
                                                        field("approval_reason"),
                                                        reason.map_or(KernelValue::None, |_| {
                                                            option_some(named_variant(
                                                                "RoutingImageApprovalReason",
                                                                "SafetyHold",
                                                            ))
                                                        }),
                                                    ),
                                                    (
                                                        field("realtime_detach_allowed"),
                                                        KernelValue::Bool(detach),
                                                    ),
                                                    (
                                                        field("requires_scoped_override"),
                                                        KernelValue::Bool(scoped),
                                                    ),
                                                ]),
                                            },
                                        );
                                        let mut authority = seeded(phase_name, baseline, active);
                                        let before = authority.state().clone();
                                        let native = authority.apply(request(
                                            "probe", required, available, denied, reason, scoped,
                                            detach, realtime,
                                        ));
                                        if let Some((family, denial)) = expected {
                                            let result = result.expect("exactly one enabled arm");
                                            assert_eq!(
                                                result.transition,
                                                transition(&format!(
                                                    "BeginImageOperation{family}{phase_name}"
                                                ))
                                            );
                                            let native =
                                                native.expect("native keeps released answer");
                                            if let Some(denial) = denial {
                                                assert!(
                                                    matches!(native.effects().first(), Some(Effect::ImageOperationDenied { operation_id, reason }) if operation_id == "probe" && *reason == denial)
                                                );
                                                assert_eq!(
                                                    authority
                                                        .state()
                                                        .model_routing_image_denials
                                                        .get("probe"),
                                                    Some(&denial)
                                                );
                                            } else {
                                                assert!(
                                                    matches!(native.effects().first(), Some(Effect::ImageOperationPhaseChanged { operation_id, .. }) if operation_id == "probe")
                                                );
                                                assert!(
                                                    !authority
                                                        .state()
                                                        .model_routing_image_denials
                                                        .contains_key("probe")
                                                );
                                            }
                                            assert_eq!(
                                                authority
                                                    .state()
                                                    .model_routing_operation_override_id,
                                                before.model_routing_operation_override_id
                                            );
                                            if active {
                                                assert!(
                                                    !authority
                                                        .state()
                                                        .model_routing_approval_phases
                                                        .contains_key("probe")
                                                );
                                            }
                                        } else {
                                            assert!(
                                                matches!(
                                                    result,
                                                    Err(
                                                        TransitionRefusal::NoMatchingTransition { .. }
                                                    )
                                                ),
                                                "{result:?}"
                                            );
                                            assert!(native.is_err());
                                            assert_eq!(authority.state(), &before);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 1152);
}

/// The released 0.9.21 priority table, including states accepted by recovery
/// but unreachable from Init (notably a consumed token without its map entry).
/// Reachability is checked separately by the original-lifecycle TLC witness.
#[test]
fn live_token_admission_preserves_released_priority_for_recovered_states() {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, MeerkatMachineAuthority as Authority,
        MeerkatMachineEffect as Effect, MeerkatMachineInput as Input,
        MeerkatMachineMutator as Mutator, MeerkatMachineSignal as Signal,
        MeerkatMachineTransitionError as Error, RunId, SessionId, SessionResidencyOwner,
    };

    fn seeded(phase_name: &str) -> Authority {
        let mut authority = Authority::new();
        authority
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        authority
            .apply(Input::RegisterSession {
                session_id: SessionId("session".into()),
                runtime_epoch_id: None,
                initial_run_start_holds: Default::default(),
            })
            .expect("register");
        if matches!(phase_name, "Attached" | "Running") {
            authority
                .apply(Input::PrepareBindings {
                    agent_runtime_id: AgentRuntimeId("runtime".into()),
                    fence_token: FenceToken(1),
                    generation: Some(Generation(1)),
                    runtime_epoch_id: None,
                    session_id: SessionId("session".into()),
                    residency_owner: SessionResidencyOwner::Session,
                })
                .expect("attach");
        }
        if phase_name == "Running" {
            authority
                .apply(Input::Prepare {
                    session_id: SessionId("session".into()),
                    run_id: RunId("run".into()),
                })
                .expect("prepare");
        } else if phase_name == "Retired" {
            authority
                .apply(Input::Retire {
                    session_id: SessionId("session".into()),
                })
                .expect("retire");
        } else if phase_name == "Stopped" {
            authority.apply(Input::RuntimeExecutorExited).expect("exit");
        }
        authority
    }

    #[derive(Debug, Clone, Copy)]
    struct Case {
        binding: u8,
        token_channel: Option<&'static str>,
        consumed: bool,
        expires: Option<u64>,
        token: &'static str,
        observed: u64,
    }
    impl Case {
        // Independent, ordered decisions from the two released family blocks
        // at v0.9.21 (2e50403ccad6a23cc74bc564b6cd5761fc77eecd).
        fn released_answer(self) -> Option<&'static str> {
            let known = self.token_channel.is_some();
            let channel_matches = self.token_channel == Some("channel");
            let valid = !self.token.is_empty() && self.observed > 0;
            let unexpired = self.expires.is_some_and(|expiry| self.observed <= expiry);
            if valid && self.binding == 3 && channel_matches && !self.consumed && unexpired {
                Some("Accepted")
            } else if self.observed > 0
                && self.binding != 3
                && (!known || (channel_matches && !self.consumed && unexpired))
            {
                Some("ChannelNotBound")
            } else if self.observed > 0 && self.binding == 3 && !known {
                Some("TokenNotFound")
            } else if valid && self.consumed {
                Some("TokenAlreadyConsumed")
            } else if valid && known && !channel_matches {
                Some("TokenChannelMismatch")
            } else if valid
                && channel_matches
                && self.expires.is_some_and(|expiry| self.observed > expiry)
            {
                Some("TokenExpired")
            } else {
                None
            }
        }
    }
    let mut cases = Vec::new();
    for binding in 0..4 {
        for token_channel in [None, Some("channel"), Some("other")] {
            for consumed in [false, true] {
                for expires in [None, Some(2), Some(4)] {
                    for token in ["token", ""] {
                        for observed in [0, 2, 3, 4] {
                            cases.push(Case {
                                binding,
                                token_channel,
                                consumed,
                                expires,
                                token,
                                observed,
                            });
                        }
                    }
                }
            }
        }
    }
    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut checked = 0;
    for phase_name in ["Idle", "Attached", "Running", "Retired", "Stopped"] {
        let base = seeded(phase_name);
        for transport in ["webrtc", "websocket"] {
            let family = if transport == "webrtc" {
                "ResolveLiveWebrtcAnswerAdmission"
            } else {
                "ResolveLiveWebsocketTokenAdmission"
            };
            for &case in &cases {
                let mut state = base.state().clone();
                let mut oracle = kernel.initial_state().expect("oracle state");
                oracle.phase = phase(phase_name);
                for (flag, name, key, value) in [
                    (1, "live_active_channel_by_session", "session", "channel"),
                    (2, "live_channel_session_by_channel", "channel", "session"),
                ] {
                    if case.binding & flag != 0 {
                        if flag == 1 {
                            state
                                .live_active_channel_by_session
                                .insert(key.into(), value.into());
                        } else {
                            state
                                .live_channel_session_by_channel
                                .insert(key.into(), value.into());
                        }
                        oracle.fields.insert(
                            field(name),
                            KernelValue::Map(BTreeMap::from([(
                                KernelValue::String(key.into()),
                                KernelValue::String(value.into()),
                            )])),
                        );
                    }
                }
                let (channels, expiries, consumed) = if transport == "webrtc" {
                    (
                        &mut state.live_webrtc_token_channel_by_token,
                        &mut state.live_webrtc_token_expires_at_ms_by_token,
                        &mut state.live_webrtc_consumed_tokens,
                    )
                } else {
                    (
                        &mut state.live_websocket_token_channel_by_token,
                        &mut state.live_websocket_token_expires_at_ms_by_token,
                        &mut state.live_websocket_consumed_tokens,
                    )
                };
                if let Some(channel) = case.token_channel {
                    channels.insert(case.token.into(), channel.into());
                    oracle.fields.insert(
                        field(&format!("live_{transport}_token_channel_by_token")),
                        KernelValue::Map(BTreeMap::from([(
                            KernelValue::String(case.token.into()),
                            KernelValue::String(channel.into()),
                        )])),
                    );
                }
                if let Some(expiry) = case.expires {
                    expiries.insert(case.token.into(), expiry);
                    oracle.fields.insert(
                        field(&format!("live_{transport}_token_expires_at_ms_by_token")),
                        KernelValue::Map(BTreeMap::from([(
                            KernelValue::String(case.token.into()),
                            KernelValue::U64(expiry),
                        )])),
                    );
                }
                if case.consumed {
                    consumed.insert(case.token.into());
                    oracle.fields.insert(
                        field(&format!("live_{transport}_consumed_tokens")),
                        KernelValue::Set(std::collections::BTreeSet::from([KernelValue::String(
                            case.token.into(),
                        )])),
                    );
                }
                // No new invariant may reject previously recoverable token state.
                let mut authority = Authority::recover_from_state(state.clone())
                    .expect("recovery boundary unchanged");
                let request = if transport == "webrtc" {
                    Input::ResolveLiveWebrtcAnswerAdmission {
                        session_id: "session".into(),
                        channel_id: "channel".into(),
                        token: case.token.into(),
                        observed_at_ms: case.observed,
                    }
                } else {
                    Input::ResolveLiveWebsocketTokenAdmission {
                        session_id: "session".into(),
                        channel_id: "channel".into(),
                        token: case.token.into(),
                        observed_at_ms: case.observed,
                    }
                };
                let outcome = kernel.transition(
                    &oracle,
                    &KernelInput {
                        variant: input(family),
                        fields: BTreeMap::from([
                            (field("session_id"), KernelValue::String("session".into())),
                            (field("channel_id"), KernelValue::String("channel".into())),
                            (field("token"), KernelValue::String(case.token.into())),
                            (field("observed_at_ms"), KernelValue::U64(case.observed)),
                        ]),
                    },
                );
                let native = authority.apply(request);
                let label = format!("{phase_name}/{transport}/{case:?}");
                if let Some(answer) = case.released_answer() {
                    let outcome = outcome.unwrap_or_else(|error| panic!("{label}: {error}"));
                    assert_eq!(
                        outcome.transition,
                        transition(&format!("{family}{answer}{phase_name}")),
                        "{label}"
                    );
                    let native = native.unwrap_or_else(|error| panic!("{label}: {error}"));
                    assert_eq!(native.effects().len(), 1, "{label}");
                    let (session, channel, token, admitted, rejection, public, sequence) =
                        match &native.effects()[0] {
                            Effect::LiveWebrtcAnswerAdmissionResolved {
                                session_id,
                                channel_id,
                                token,
                                admitted,
                                rejection,
                                public_error_class,
                                sequence,
                            } => (
                                session_id,
                                channel_id,
                                token,
                                *admitted,
                                rejection.map(|r| format!("{r:?}")),
                                public_error_class.map(|class| format!("{class:?}")),
                                *sequence,
                            ),
                            Effect::LiveWebsocketTokenAdmissionResolved {
                                session_id,
                                channel_id,
                                token,
                                admitted,
                                rejection,
                                public_error_class,
                                sequence,
                            } => (
                                session_id,
                                channel_id,
                                token,
                                *admitted,
                                rejection.map(|r| format!("{r:?}")),
                                public_error_class.map(|class| format!("{class:?}")),
                                *sequence,
                            ),
                            other => panic!("{label}: unexpected effect {other:?}"),
                        };
                    assert_eq!(
                        (session.as_str(), channel.as_str(), token.as_str()),
                        ("session", "channel", case.token)
                    );
                    assert_eq!(admitted, answer == "Accepted", "{label}");
                    assert_eq!(
                        rejection.as_deref(),
                        (answer != "Accepted").then_some(answer),
                        "{label}"
                    );
                    assert_eq!(
                        public.as_deref(),
                        (answer != "Accepted").then_some(if transport == "webrtc" {
                            "InvalidParams"
                        } else {
                            "InvalidToken"
                        })
                    );
                    assert_eq!(sequence, 1);
                    let (counter, consumed) = if transport == "webrtc" {
                        (
                            &mut state.live_webrtc_answer_admission_sequence,
                            &mut state.live_webrtc_consumed_tokens,
                        )
                    } else {
                        (
                            &mut state.live_websocket_token_admission_sequence,
                            &mut state.live_websocket_consumed_tokens,
                        )
                    };
                    *counter += 1;
                    if matches!(answer, "Accepted" | "TokenChannelMismatch" | "TokenExpired") {
                        consumed.insert(case.token.into());
                    }
                    assert_eq!(
                        authority.state(),
                        &state,
                        "only the released counter/consumption effects: {label}"
                    );
                } else {
                    assert!(
                        matches!(outcome, Err(TransitionRefusal::NoMatchingTransition { .. })),
                        "{label}: {outcome:?}"
                    );
                    let absent_expiry = case.expires.is_none()
                        && case.token_channel == Some("channel")
                        && !case.consumed
                        && case.observed > 0
                        && (!case.token.is_empty() || case.binding != 3);
                    if absent_expiry {
                        assert!(
                            matches!(native, Err(Error::AbsentMapKey { .. })),
                            "{label}: {native:?}"
                        );
                    } else {
                        assert!(
                            matches!(native, Err(Error::GuardRejected { .. })),
                            "{label}: {native:?}"
                        );
                    }
                    assert_eq!(
                        authority.state(),
                        &state,
                        "refusal changes no state: {label}"
                    );
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 5760);
}

/// A supervisor rotation that ended leaves a terminal receipt under its
/// operation id. A revoke of the supervisor clears the rotation in flight and
/// keeps that receipt, and a later bind keeps it too. A replay of the
/// submission must then find exactly one arm: the receipt answers a replay
/// that matches it, and a submission that only shares the operation id is
/// refused as it was. The typed authority takes the first arm that matches,
/// so the answers pinned here are the released ones; this kernel must find
/// one arm and give the same answer. Both executors are driven through the
/// real inputs, so every state here is one the machine reaches.
#[test]
fn meerkat_rotation_replay_after_a_revoke_has_one_arm_and_keeps_the_released_answer() {
    use std::collections::BTreeSet;

    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator as Mutator,
        MeerkatMachineSignal as Signal, SessionId, SupervisorRotationRejectionKind as Rejection,
        SupervisorRotationSubmissionResultKind as ResultKind,
    };

    // A supervisor identity: name, peer id, address, signing key.
    type Identity = (&'static str, &'static str, &'static str, &'static str);
    const FIRST: Identity = ("first", "first-peer", "first-address", "first-key");
    const SECOND: Identity = ("second", "second-peer", "second-address", "second-key");
    const TARGET: Identity = ("target", "target-peer", "target-address", "target-key");

    #[derive(Debug, Clone, Copy)]
    struct Submit {
        operation_id: &'static str,
        target: Identity,
        target_epoch: u64,
        preflight_rejected: bool,
        sender: Identity,
    }

    #[derive(Debug, Clone, Copy)]
    enum Step {
        Bind(Identity, u64),
        Submit(Submit),
        Revoke(Identity, u64),
        RevokeDone(Identity, u64),
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Answer {
        /// The retained receipt answers, with the rejection it recorded.
        Receipt(Option<Rejection>),
        /// No receipt answers and the sender is not the bound supervisor.
        SenderMismatch,
    }

    fn typed(step: Step) -> Input {
        match step {
            Step::Bind((name, peer_id, address, key), epoch) => Input::BindSupervisor {
                name: name.into(),
                peer_id: peer_id.into(),
                address: address.into(),
                signing_public_key: key.into(),
                epoch,
            },
            Step::Submit(submit) => Input::SubmitSupervisorRotation {
                operation_id: submit.operation_id.into(),
                next_name: submit.target.0.into(),
                next_peer_id: submit.target.1.into(),
                next_address: submit.target.2.into(),
                next_signing_public_key: submit.target.3.into(),
                next_epoch: submit.target_epoch,
                preflight_rejection: submit
                    .preflight_rejected
                    .then_some(Rejection::InvalidTarget),
                sender_peer_id: Some(submit.sender.1.into()),
                sender_signing_public_key: Some(submit.sender.3.into()),
            },
            Step::Revoke((_, peer_id, _, _), epoch) => Input::RevokeSupervisor {
                peer_id: peer_id.into(),
                epoch,
            },
            Step::RevokeDone((_, peer_id, _, _), epoch) => Input::SupervisorTrustEdgeRevoked {
                peer_id: peer_id.into(),
                epoch,
            },
        }
    }

    fn oracle(step: Step) -> KernelInput {
        let text = |value: &str| KernelValue::String(value.into());
        let (variant, fields) = match step {
            Step::Bind((name, peer_id, address, key), epoch) => (
                "BindSupervisor",
                vec![
                    ("name", text(name)),
                    ("peer_id", text(peer_id)),
                    ("address", text(address)),
                    ("signing_public_key", text(key)),
                    ("epoch", KernelValue::U64(epoch)),
                ],
            ),
            Step::Submit(submit) => (
                "SubmitSupervisorRotation",
                vec![
                    ("operation_id", text(submit.operation_id)),
                    ("next_name", text(submit.target.0)),
                    ("next_peer_id", text(submit.target.1)),
                    ("next_address", text(submit.target.2)),
                    ("next_signing_public_key", text(submit.target.3)),
                    ("next_epoch", KernelValue::U64(submit.target_epoch)),
                    (
                        "preflight_rejection",
                        if submit.preflight_rejected {
                            option_some(named_variant(
                                "SupervisorRotationRejectionKind",
                                "InvalidTarget",
                            ))
                        } else {
                            KernelValue::None
                        },
                    ),
                    ("sender_peer_id", option_some(text(submit.sender.1))),
                    (
                        "sender_signing_public_key",
                        option_some(text(submit.sender.3)),
                    ),
                ],
            ),
            Step::Revoke((_, peer_id, _, _), epoch) => (
                "RevokeSupervisor",
                vec![
                    ("peer_id", text(peer_id)),
                    ("epoch", KernelValue::U64(epoch)),
                ],
            ),
            Step::RevokeDone((_, peer_id, _, _), epoch) => (
                "SupervisorTrustEdgeRevoked",
                vec![
                    ("peer_id", text(peer_id)),
                    ("epoch", KernelValue::U64(epoch)),
                ],
            ),
        };
        KernelInput {
            variant: input(variant),
            fields: fields
                .into_iter()
                .map(|(name, value)| (field(name), value))
                .collect(),
        }
    }

    // The two ways a rotation ends with a receipt while the first supervisor
    // stays bound at epoch 0: it adopts the current supervisor (completed),
    // or its target fails the preflight (rejected).
    let adopted = Submit {
        operation_id: "rotation",
        target: FIRST,
        target_epoch: 0,
        preflight_rejected: false,
        sender: FIRST,
    };
    let refused = Submit {
        operation_id: "rotation",
        target: TARGET,
        target_epoch: 1,
        preflight_rejected: true,
        sender: FIRST,
    };
    let completed = [Step::Bind(FIRST, 0), Step::Submit(adopted)];
    let rejected = [Step::Bind(FIRST, 0), Step::Submit(refused)];
    let revoke = [Step::Revoke(FIRST, 0)];
    let rebind = [
        Step::Revoke(FIRST, 0),
        Step::RevokeDone(FIRST, 0),
        Step::Bind(SECOND, 5),
    ];
    let invalid_target = Answer::Receipt(Some(Rejection::InvalidTarget));

    // label, the steps that end the rotation, the steps after it, the replay,
    // the one arm that answers, its answer.
    let cells: [(&str, &[Step], &[Step], Submit, &str, Answer); 9] = [
        (
            "completed, still bound, same submission",
            &completed,
            &[],
            adopted,
            "ExistingCompleted",
            Answer::Receipt(None),
        ),
        (
            "completed, revoked, same submission",
            &completed,
            &revoke,
            adopted,
            "ExistingCompleted",
            Answer::Receipt(None),
        ),
        (
            "completed, revoked, same operation with another target epoch",
            &completed,
            &revoke,
            Submit {
                target_epoch: 1,
                ..adopted
            },
            "Unavailable",
            Answer::SenderMismatch,
        ),
        (
            "completed, revoked, another operation",
            &completed,
            &revoke,
            Submit {
                operation_id: "another",
                ..adopted
            },
            "Unavailable",
            Answer::SenderMismatch,
        ),
        (
            "completed, bound to a second supervisor, same submission from the first",
            &completed,
            &rebind,
            adopted,
            "ExistingCompleted",
            Answer::Receipt(None),
        ),
        (
            "completed, bound to a second supervisor, same submission from the second",
            &completed,
            &rebind,
            Submit {
                sender: SECOND,
                ..adopted
            },
            "ExistingCompleted",
            Answer::Receipt(None),
        ),
        (
            "rejected, still bound, same submission",
            &rejected,
            &[],
            refused,
            "ExistingRejected",
            invalid_target,
        ),
        (
            "rejected, revoked, same submission",
            &rejected,
            &revoke,
            refused,
            "ExistingRejected",
            invalid_target,
        ),
        (
            "rejected, revoked, same operation with another target epoch",
            &rejected,
            &revoke,
            Submit {
                target_epoch: 2,
                ..refused
            },
            "Unavailable",
            Answer::SenderMismatch,
        ),
    ];

    let kernel = GeneratedMachineKernel::new(meerkat_machine());
    let mut failures = Vec::new();
    for (label, ending, after, replay, arm, answer) in cells {
        let mut authority = Authority::new();
        authority
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        authority
            .apply(Input::RegisterSession {
                session_id: SessionId("session".into()),
                runtime_epoch_id: None,
                initial_run_start_holds: Default::default(),
            })
            .expect("register");
        let mut state = kernel
            .transition_signal(
                &kernel.initial_state().expect("oracle state"),
                &KernelSignal {
                    variant: signal("Initialize"),
                    fields: BTreeMap::new(),
                },
            )
            .expect("oracle initialize")
            .next_state;
        state = kernel
            .transition(
                &state,
                &KernelInput {
                    variant: input("RegisterSession"),
                    fields: BTreeMap::from([
                        (field("session_id"), named_string("SessionId", "session")),
                        (field("runtime_epoch_id"), KernelValue::None),
                        (
                            field("initial_run_start_holds"),
                            KernelValue::Set(BTreeSet::new()),
                        ),
                    ]),
                },
            )
            .expect("oracle register")
            .next_state;
        for &step in ending.iter().chain(after) {
            authority
                .apply(typed(step))
                .unwrap_or_else(|refusal| panic!("{label}: typed {step:?} refused: {refusal}"));
            state = kernel
                .transition(&state, &oracle(step))
                .unwrap_or_else(|refusal| panic!("{label}: oracle {step:?} refused: {refusal}"))
                .next_state;
        }

        let (result, rejection, previous) = match answer {
            Answer::Receipt(rejection) => (ResultKind::ExistingTerminal, rejection, Some(FIRST)),
            Answer::SenderMismatch => (ResultKind::Conflict, Some(Rejection::SenderMismatch), None),
        };

        let kernel_answer = kernel.transition(&state, &oracle(Step::Submit(replay)));
        let kernel_agrees = match &kernel_answer {
            Ok(outcome) => {
                let optional =
                    |value: Option<KernelValue>| value.map_or(KernelValue::None, option_some);
                let expected = [
                    (
                        "result",
                        named_variant(
                            "SupervisorRotationSubmissionResultKind",
                            &format!("{result:?}"),
                        ),
                    ),
                    (
                        "rejection",
                        optional(rejection.map(|kind| {
                            named_variant("SupervisorRotationRejectionKind", &format!("{kind:?}"))
                        })),
                    ),
                    (
                        "previous_peer_id",
                        optional(previous.map(|identity| KernelValue::String(identity.1.into()))),
                    ),
                    (
                        "previous_epoch",
                        optional(previous.map(|_| KernelValue::U64(0))),
                    ),
                ];
                outcome.transition == transition(&format!("SubmitSupervisorRotation{arm}Idle"))
                    && outcome.next_state == state
                    && matches!(
                        outcome.effects.as_slice(),
                        [resolved] if resolved.variant == effect("SupervisorRotationSubmissionResolved")
                            && expected.iter().all(|(name, value)| {
                                resolved.fields.get(&field(name)) == Some(value)
                            })
                    )
            }
            Err(_) => false,
        };
        let kernel_summary = match &kernel_answer {
            Ok(outcome) => format!("{} emitting {:?}", outcome.transition, outcome.effects),
            Err(refusal) => format!("refused: {refusal}"),
        };

        // The typed authority asserts one enabled arm in a debug build of
        // this test, so its answer is taken behind a panic boundary.
        let reached = authority.state().clone();
        let mut probe = Authority::recover_from_state(reached.clone())
            .expect("the reached state satisfies the invariants");
        let typed_answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            probe
                .apply(typed(Step::Submit(replay)))
                .map(|applied| applied.effects().to_vec())
        }));
        let resolved = Effect::SupervisorRotationSubmissionResolved {
            operation_id: replay.operation_id.into(),
            result,
            rejection,
            previous_name: previous.map(|identity| identity.0.into()),
            previous_peer_id: previous.map(|identity| identity.1.into()),
            previous_address: previous.map(|identity| identity.2.into()),
            previous_signing_public_key: previous.map(|identity| identity.3.into()),
            previous_epoch: previous.map(|_| 0),
        };
        let typed_agrees = match &typed_answer {
            Ok(Ok(effects)) => effects.as_slice() == [resolved] && probe.state() == &reached,
            _ => false,
        };
        let typed_summary = match &typed_answer {
            Ok(Ok(effects)) => format!("emitting {effects:?}"),
            Ok(Err(refusal)) => format!("refused: {refusal}"),
            Err(payload) => format!(
                "panicked: {}",
                payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("a payload that is no text")
            ),
        };

        if !(kernel_agrees && typed_agrees) {
            failures.push(format!(
                "{label}: expected {arm} answering {answer:?}\n    kernel: {kernel_summary}\n    typed authority: {typed_summary}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "a replayed rotation submission must have one arm and keep its released answer:\n{}",
        failures.join("\n")
    );
}

mod placed_recovery_oracle_rows {
    use super::*;
    use meerkat_machine_schema::catalog::dsl::mob_machine as native;
    use native::MobMachineMutator;

    fn endpoint(peer: &str) -> native::MemberPeerEndpoint {
        native::MemberPeerEndpoint::new(
            native::PeerName(format!("mob/worker/{peer}")),
            native::PeerId(peer.to_owned()),
            native::PeerAddress("tcp://placed-member.test:4200".into()),
            native::PeerSigningKey([3; 32]),
        )
    }

    fn endpoint_value(peer: &str) -> KernelValue {
        // PeerSigningKey is opaque text in this oracle's existing metadata.
        // These rows compare identity/routing semantics, not key serialization.
        KernelValue::Named {
            type_name: NamedTypeId::parse("MemberPeerEndpoint").expect("endpoint type"),
            value: Box::new(KernelValue::Map(BTreeMap::from([
                (
                    KernelValue::String("name".into()),
                    named_string("PeerName", &format!("mob/worker/{peer}")),
                ),
                (
                    KernelValue::String("peer_id".into()),
                    named_string("PeerId", peer),
                ),
                (
                    KernelValue::String("address".into()),
                    named_string("PeerAddress", "tcp://placed-member.test:4200"),
                ),
                (
                    KernelValue::String("signing_key".into()),
                    named_string("PeerSigningKey", "member-key"),
                ),
                (
                    KernelValue::String("transport".into()),
                    named_string("PeerTransportKind", "Tcp"),
                ),
            ]))),
        }
    }

    fn setup() -> (
        native::MobMachineAuthority,
        GeneratedMachineKernel,
        KernelState,
    ) {
        let mut authority = native::MobMachineAuthority::new();
        let kernel = GeneratedMachineKernel::new(mob_machine());
        let mut state = kernel.initial_state().expect("initial Mob state");
        let signals = [
            (
                native::MobMachineSignal::RecoverOwnerBridgeSession {
                    bridge_session_id: native::SessionId("owner-session".into()),
                    destroy_on_owner_archive: false,
                    implicit_delegation_mob: false,
                },
                KernelSignal {
                    variant: signal("RecoverOwnerBridgeSession"),
                    fields: BTreeMap::from([
                        (
                            field("bridge_session_id"),
                            named_string("SessionId", "owner-session"),
                        ),
                        (field("destroy_on_owner_archive"), KernelValue::Bool(false)),
                        (field("implicit_delegation_mob"), KernelValue::Bool(false)),
                    ]),
                },
            ),
            (
                native::MobMachineSignal::RecoverHostBinding {
                    host_id: native::HostId("placed-host".into()),
                    pubkey: native::PeerSigningKey([8; 32]),
                    endpoint: native::PeerAddress("tcp://placed-host.test:4100".into()),
                    epoch: 1,
                    binding_generation: 1,
                    protocol_min: 4,
                    protocol_max: 4,
                    engine_version: "recovery-test".into(),
                    durable_sessions: true,
                    autonomous_members: true,
                    hard_cancel_member: true,
                    tracked_input_cancel: true,
                    member_work_orders: false,
                    memory_store: true,
                    mcp: true,
                    resolvable_providers: std::collections::BTreeSet::from(["anthropic".into()]),
                    approval_forwarding: false,
                    live_endpoint: None,
                },
                KernelSignal {
                    variant: signal("RecoverHostBinding"),
                    fields: BTreeMap::from([
                        (field("host_id"), named_string("HostId", "placed-host")),
                        (field("pubkey"), named_string("PeerSigningKey", "host-key")),
                        (
                            field("endpoint"),
                            named_string("PeerAddress", "tcp://placed-host.test:4100"),
                        ),
                        (field("epoch"), KernelValue::U64(1)),
                        (field("binding_generation"), KernelValue::U64(1)),
                        (field("protocol_min"), KernelValue::U64(4)),
                        (field("protocol_max"), KernelValue::U64(4)),
                        (
                            field("engine_version"),
                            KernelValue::String("recovery-test".into()),
                        ),
                        (field("durable_sessions"), KernelValue::Bool(true)),
                        (field("autonomous_members"), KernelValue::Bool(true)),
                        (field("hard_cancel_member"), KernelValue::Bool(true)),
                        (field("tracked_input_cancel"), KernelValue::Bool(true)),
                        (field("member_work_orders"), KernelValue::Bool(false)),
                        (field("memory_store"), KernelValue::Bool(true)),
                        (field("mcp"), KernelValue::Bool(true)),
                        (
                            field("resolvable_providers"),
                            KernelValue::Set(std::collections::BTreeSet::from([
                                KernelValue::String("anthropic".into()),
                            ])),
                        ),
                        (field("approval_forwarding"), KernelValue::Bool(false)),
                        (field("live_endpoint"), KernelValue::None),
                    ]),
                },
            ),
        ];
        for (typed, interpreted) in signals {
            assert!(
                authority
                    .apply_signal(typed)
                    .expect("production setup")
                    .effects()
                    .is_empty()
            );
            let outcome = kernel
                .transition_signal(&state, &interpreted)
                .expect("oracle setup");
            assert!(outcome.effects.is_empty());
            state = outcome.next_state;
        }
        (authority, kernel, state)
    }

    fn recovery(name: &str, peer: &str, fence: u64) -> (native::MobMachineSignal, KernelSignal) {
        (
            native::MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: native::PlacedSpawnId(format!("spawn-{name}")),
                agent_identity: native::AgentIdentity::from(name),
                agent_runtime_id: native::AgentRuntimeId(format!("{name}:0")),
                generation: native::Generation(0),
                fence_token: native::FenceToken(fence),
                host_id: native::HostId("placed-host".into()),
                host_binding_generation: 1,
                member_session_id: native::SessionId(format!("session-{name}")),
                member_peer_endpoint: endpoint(peer),
                profile_name: "worker".into(),
                runtime_mode: native::SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: false,
                provision_operation_id: format!("operation-{name}"),
                operation_owner_session_id: native::SessionId("owner-session".into()),
                member_work_orders: false,
            },
            KernelSignal {
                variant: signal("RecoverCommittedPlacedSpawn"),
                fields: BTreeMap::from([
                    (
                        field("spawn_id"),
                        named_string("PlacedSpawnId", &format!("spawn-{name}")),
                    ),
                    (field("agent_identity"), named_string("AgentIdentity", name)),
                    (
                        field("agent_runtime_id"),
                        named_string("AgentRuntimeId", &format!("{name}:0")),
                    ),
                    (field("generation"), named_u64("Generation", 0)),
                    (field("fence_token"), named_u64("FenceToken", fence)),
                    (field("host_id"), named_string("HostId", "placed-host")),
                    (field("host_binding_generation"), KernelValue::U64(1)),
                    (
                        field("member_session_id"),
                        named_string("SessionId", &format!("session-{name}")),
                    ),
                    (field("member_peer_endpoint"), endpoint_value(peer)),
                    (field("profile_name"), KernelValue::String("worker".into())),
                    (
                        field("runtime_mode"),
                        named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
                    ),
                    (field("external_addressable"), KernelValue::Bool(false)),
                    (
                        field("provision_operation_id"),
                        KernelValue::String(format!("operation-{name}")),
                    ),
                    (
                        field("operation_owner_session_id"),
                        named_string("SessionId", "owner-session"),
                    ),
                    (field("member_work_orders"), KernelValue::Bool(false)),
                ]),
            },
        )
    }

    fn seat(
        authority: &mut native::MobMachineAuthority,
        kernel: &GeneratedMachineKernel,
        state: &mut KernelState,
        name: &str,
        peer: &str,
        fence: u64,
    ) {
        let (typed, interpreted) = recovery(name, peer, fence);
        let mut expected = authority.state().clone();
        let mut expected_oracle = state.clone();
        let identity = native::AgentIdentity::from(name);
        let runtime = native::AgentRuntimeId(format!("{name}:0"));
        expected.live_runtime_ids.insert(runtime.clone());
        expected
            .runtime_fence_tokens
            .insert(runtime.clone(), native::FenceToken(fence));
        expected
            .identity_to_runtime
            .insert(identity.clone(), runtime.clone());
        expected
            .identity_runtime_generations
            .insert(identity.clone(), native::Generation(0));
        expected
            .identity_runtime_fence_tokens
            .insert(identity.clone(), native::FenceToken(fence));
        expected
            .member_profile_names
            .insert(identity.clone(), "worker".into());
        expected
            .member_runtime_modes
            .insert(identity.clone(), native::SpawnPolicyRuntimeMode::TurnDriven);
        expected.member_session_bindings.insert(
            identity.clone(),
            native::SessionId(format!("session-{name}")),
        );
        expected
            .member_peer_ids
            .insert(identity.clone(), native::PeerId(peer.into()));
        expected
            .member_peer_endpoints
            .insert(identity.clone(), endpoint(peer));
        expected
            .member_placement
            .insert(identity.clone(), native::HostId("placed-host".into()));
        expected.current_placed_spawn_ids.insert(
            identity.clone(),
            native::PlacedSpawnId(format!("spawn-{name}")),
        );
        expected
            .current_placed_spawn_host_binding_generations
            .insert(identity.clone(), 1);
        expected
            .current_placed_spawn_provision_operation_ids
            .insert(identity.clone(), format!("operation-{name}"));
        expected
            .current_placed_spawn_operation_owner_session_ids
            .insert(identity.clone(), native::SessionId("owner-session".into()));
        expected
            .member_state_markers
            .insert(runtime.clone(), native::MobMemberState::Active);
        expected
            .member_materialization
            .insert(identity, native::MemberMaterializationPhase::Live);
        expected.topology_epoch += 1;

        let runtime_value = named_string("AgentRuntimeId", &format!("{name}:0"));
        let identity_value = named_string("AgentIdentity", name);
        let KernelValue::Set(live) = expected_oracle
            .fields
            .get_mut(&field("live_runtime_ids"))
            .expect("live field")
        else {
            panic!("live set")
        };
        live.insert(runtime_value.clone());
        for (map, key, value) in [
            (
                "runtime_fence_tokens",
                runtime_value.clone(),
                named_u64("FenceToken", fence),
            ),
            (
                "identity_to_runtime",
                identity_value.clone(),
                runtime_value.clone(),
            ),
            (
                "identity_runtime_generations",
                identity_value.clone(),
                named_u64("Generation", 0),
            ),
            (
                "identity_runtime_fence_tokens",
                identity_value.clone(),
                named_u64("FenceToken", fence),
            ),
            (
                "member_profile_names",
                identity_value.clone(),
                KernelValue::String("worker".into()),
            ),
            (
                "member_runtime_modes",
                identity_value.clone(),
                named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
            ),
            (
                "member_session_bindings",
                identity_value.clone(),
                named_string("SessionId", &format!("session-{name}")),
            ),
            (
                "member_peer_ids",
                identity_value.clone(),
                named_string("PeerId", peer),
            ),
            (
                "member_peer_endpoints",
                identity_value.clone(),
                endpoint_value(peer),
            ),
            (
                "member_placement",
                identity_value.clone(),
                named_string("HostId", "placed-host"),
            ),
            (
                "current_placed_spawn_ids",
                identity_value.clone(),
                named_string("PlacedSpawnId", &format!("spawn-{name}")),
            ),
            (
                "current_placed_spawn_host_binding_generations",
                identity_value.clone(),
                KernelValue::U64(1),
            ),
            (
                "current_placed_spawn_provision_operation_ids",
                identity_value.clone(),
                KernelValue::String(format!("operation-{name}")),
            ),
            (
                "current_placed_spawn_operation_owner_session_ids",
                identity_value.clone(),
                named_string("SessionId", "owner-session"),
            ),
            (
                "member_state_markers",
                runtime_value,
                named_variant("MobMemberState", "Active"),
            ),
            (
                "member_materialization",
                identity_value,
                named_variant("MemberMaterializationPhase", "Live"),
            ),
        ] {
            let KernelValue::Map(values) = expected_oracle
                .fields
                .get_mut(&field(map))
                .expect("map field")
            else {
                panic!("expected map {map}")
            };
            values.insert(key, value);
        }
        let KernelValue::U64(epoch) = expected_oracle
            .fields
            .get_mut(&field("topology_epoch"))
            .expect("topology epoch")
        else {
            panic!("u64 epoch")
        };
        *epoch += 1;
        let actual = authority
            .apply_signal(typed)
            .expect("production recovers distinct peer");
        assert!(actual.effects().is_empty());
        assert_eq!(authority.state(), &expected);
        let actual = kernel
            .transition_signal(state, &interpreted)
            .expect("public oracle recovers the same member");
        assert_eq!(
            actual.transition,
            transition("RecoverCommittedPlacedSpawnRunning")
        );
        assert!(actual.effects.is_empty());
        assert_eq!(actual.next_state, expected_oracle);
        *state = actual.next_state;
    }

    #[test]
    fn mob_placed_recovery_matches_production_for_distinct_peers() {
        let (mut authority, kernel, mut state) = setup();
        seat(&mut authority, &kernel, &mut state, "first", "peer-a", 51);
        // The second recovery executes both nonempty ownership quantifiers.
        seat(&mut authority, &kernel, &mut state, "second", "peer-b", 52);
    }

    /// A recovered host and existing member precede the live remote-spawn ladder.
    /// Both peer-ownership quantifiers are nonempty; no state fields are seeded.
    #[test]
    fn mob_remote_membership_commit_matches_production_and_refuses_peer_collisions() {
        let (mut authority, kernel, mut state) = setup();
        seat(&mut authority, &kernel, &mut state, "first", "peer-a", 51);
        let identity = native::AgentIdentity::from("second");
        let runtime = native::AgentRuntimeId("second:0".into());
        let identity_value = named_string("AgentIdentity", "second");
        let runtime_value = named_string("AgentRuntimeId", "second:0");
        let host_value = named_string("HostId", "placed-host");
        let session_value = named_string("SessionId", "session-second");
        let spawn_value = named_string("PlacedSpawnId", "spawn-second");
        let owner_value = named_string("SessionId", "owner-session");
        let generation_value = named_u64("Generation", 0);
        let fence_value = named_u64("FenceToken", 52);
        let text = |value: &str| KernelValue::String(value.into());
        let request = |name: &str, values: Vec<(&str, KernelValue)>| KernelInput {
            variant: input(name),
            fields: values
                .into_iter()
                .map(|(name, value)| (field(name), value))
                .collect(),
        };

        authority
            .apply(native::MobMachineInput::AuthorizeSpawnProfile {
                agent_identity: identity.clone(),
                profile_name: "worker".into(),
                model: "test-model".into(),
                profile_material_digest: "material-second".into(),
                tool_config_digest: "tools".into(),
                skills_digest: "skills".into(),
                provider_params_digest: None,
                output_schema_digest: None,
                external_addressable: false,
                resolved_spec_digest: Some("spec-second".into()),
            })
            .expect("production authorizes the new member's profile");
        let authorized = kernel
            .transition(
                &state,
                &request(
                    "AuthorizeSpawnProfile",
                    vec![
                        ("agent_identity", identity_value.clone()),
                        ("profile_name", text("worker")),
                        ("model", text("test-model")),
                        ("profile_material_digest", text("material-second")),
                        ("tool_config_digest", text("tools")),
                        ("skills_digest", text("skills")),
                        ("provider_params_digest", KernelValue::None),
                        ("output_schema_digest", KernelValue::None),
                        ("external_addressable", KernelValue::Bool(false)),
                        ("resolved_spec_digest", option_some(text("spec-second"))),
                    ],
                ),
            )
            .expect("oracle authorizes the same profile");
        assert_eq!(
            authorized.transition,
            transition("AuthorizeSpawnProfileRunning")
        );
        state = authorized.next_state;

        authority
            .apply(native::MobMachineInput::BeginSpawnExec {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime.clone(),
                fence_token: native::FenceToken(52),
                generation: native::Generation(0),
                profile_material_digest: "material-second".into(),
                external_addressable: false,
                runtime_mode: native::SpawnPolicyRuntimeMode::TurnDriven,
                bridge_session_id: None,
                replacing: None,
                placement: Some(native::HostId("placed-host".into())),
                workgraph_required: false,
                member_work_orders_required: false,
                rust_bundles_present: false,
                per_spawn_external_tools_present: false,
                mob_default_external_tools_present: false,
                default_llm_client_override_present: false,
                host_surface_mcp_allowlist_present: false,
                inherited_tool_filter_present: false,
                shell_env_present: false,
                mcp_stdio_env_present: false,
                mcp_http_headers_present: false,
                memory_required: false,
                mcp_required: false,
                resume_session_id: None,
                placed_spawn_id: Some(native::PlacedSpawnId("spawn-second".into())),
                placed_provision_operation_id: Some("operation-second".into()),
                placed_operation_owner_session_id: Some(native::SessionId("owner-session".into())),
                effective_profile_override_present: false,
                effective_model_override_present: false,
                entry_custody: false,
                created_custody: false,
            })
            .expect("production opens a remote materialization attempt");
        let mut begin = request(
            "BeginSpawnExec",
            vec![
                ("agent_identity", identity_value.clone()),
                ("agent_runtime_id", runtime_value.clone()),
                ("fence_token", fence_value.clone()),
                ("generation", generation_value.clone()),
                ("profile_material_digest", text("material-second")),
                (
                    "runtime_mode",
                    named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
                ),
                ("bridge_session_id", KernelValue::None),
                ("replacing", KernelValue::None),
                ("placement", option_some(host_value.clone())),
                ("resume_session_id", KernelValue::None),
                ("placed_spawn_id", option_some(spawn_value.clone())),
                (
                    "placed_provision_operation_id",
                    option_some(text("operation-second")),
                ),
                (
                    "placed_operation_owner_session_id",
                    option_some(owner_value.clone()),
                ),
            ],
        );
        for name in [
            "external_addressable",
            "workgraph_required",
            "member_work_orders_required",
            "rust_bundles_present",
            "per_spawn_external_tools_present",
            "mob_default_external_tools_present",
            "default_llm_client_override_present",
            "host_surface_mcp_allowlist_present",
            "inherited_tool_filter_present",
            "shell_env_present",
            "mcp_stdio_env_present",
            "mcp_http_headers_present",
            "memory_required",
            "mcp_required",
            "effective_profile_override_present",
            "effective_model_override_present",
            "entry_custody",
            "created_custody",
        ] {
            begin.fields.insert(field(name), KernelValue::Bool(false));
        }
        let opened = kernel
            .transition(&state, &begin)
            .expect("oracle opens the same remote attempt");
        assert_eq!(opened.transition, transition("BeginSpawnExecRemote"));
        state = opened.next_state;
        assert_eq!(
            authority.state().spawn_exec_phase.get(&identity),
            Some(&native::SpawnExecPhase::MaterializePending)
        );
        assert_eq!(authority.state().member_peer_endpoints.len(), 1);
        assert_eq!(authority.state().mob_hosts.len(), 1);
        let before = authority.state().clone();
        let before_oracle = state.clone();

        let commit = |peer: &str| native::MobMachineInput::CommitSpawnMembership {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime.clone(),
            fence_token: native::FenceToken(52),
            generation: native::Generation(0),
            profile_material_digest: "material-second".into(),
            external_addressable: false,
            runtime_mode: native::SpawnPolicyRuntimeMode::TurnDriven,
            bridge_session_id: Some(native::SessionId("session-second".into())),
            replacing: None,
            member_peer_endpoint: Some(endpoint(peer)),
            spec_digest_echo: Some("spec-second".into()),
            ack_engine_version: Some("recovery-test".into()),
            placed_spawn_id: Some(native::PlacedSpawnId("spawn-second".into())),
            provision_operation_id: Some("operation-second".into()),
            definition_wiring_exempt: false,
        };
        let oracle_commit = |peer: &str| {
            request(
                "CommitSpawnMembership",
                vec![
                    ("agent_identity", identity_value.clone()),
                    ("agent_runtime_id", runtime_value.clone()),
                    ("fence_token", fence_value.clone()),
                    ("generation", generation_value.clone()),
                    ("profile_material_digest", text("material-second")),
                    ("external_addressable", KernelValue::Bool(false)),
                    (
                        "runtime_mode",
                        named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
                    ),
                    ("bridge_session_id", option_some(session_value.clone())),
                    ("replacing", KernelValue::None),
                    ("member_peer_endpoint", option_some(endpoint_value(peer))),
                    ("spec_digest_echo", option_some(text("spec-second"))),
                    ("ack_engine_version", option_some(text("recovery-test"))),
                    ("placed_spawn_id", option_some(spawn_value.clone())),
                    (
                        "provision_operation_id",
                        option_some(text("operation-second")),
                    ),
                    ("definition_wiring_exempt", KernelValue::Bool(false)),
                ],
            )
        };
        // These are well-typed acknowledgements against the reached state,
        // not malformed-record controls. Each must fail its ownership guard.
        for peer in ["peer-a", "placed-host"] {
            assert!(matches!(
                authority.apply(commit(peer)),
                Err(native::MobMachineTransitionError::GuardRejected { .. })
            ));
            assert_eq!(authority.state(), &before);
            assert!(matches!(
                kernel.transition(&state, &oracle_commit(peer)),
                Err(TransitionRefusal::NoMatchingTransition { .. })
            ));
            assert_eq!(state, before_oracle);
        }
        let actual = authority
            .apply(commit("peer-b"))
            .expect("production commits the distinct remote peer");
        let interpreted = kernel
            .transition(&state, &oracle_commit("peer-b"))
            .expect("oracle commits the distinct remote peer");
        assert_eq!(
            interpreted.transition,
            transition("CommitSpawnMembershipRemote")
        );

        // Specify the delta independently, then compare the entire state. The
        // already seated member, host, high-water marks and unrelated fields stay.
        let mut expected = before;
        expected.live_runtime_ids.insert(runtime.clone());
        expected
            .runtime_fence_tokens
            .insert(runtime.clone(), native::FenceToken(52));
        expected
            .identity_to_runtime
            .insert(identity.clone(), runtime.clone());
        expected
            .identity_runtime_generations
            .insert(identity.clone(), native::Generation(0));
        expected
            .identity_runtime_fence_tokens
            .insert(identity.clone(), native::FenceToken(52));
        expected
            .member_profile_names
            .insert(identity.clone(), "worker".into());
        expected
            .member_runtime_modes
            .insert(identity.clone(), native::SpawnPolicyRuntimeMode::TurnDriven);
        expected
            .member_session_bindings
            .insert(identity.clone(), native::SessionId("session-second".into()));
        expected
            .member_peer_ids
            .insert(identity.clone(), native::PeerId("peer-b".into()));
        expected
            .member_peer_endpoints
            .insert(identity.clone(), endpoint("peer-b"));
        expected
            .member_materialization
            .insert(identity.clone(), native::MemberMaterializationPhase::Live);
        expected.current_placed_spawn_ids.insert(
            identity.clone(),
            native::PlacedSpawnId("spawn-second".into()),
        );
        expected
            .current_placed_spawn_host_binding_generations
            .insert(identity.clone(), 1);
        expected
            .current_placed_spawn_provision_operation_ids
            .insert(identity.clone(), "operation-second".into());
        expected
            .current_placed_spawn_operation_owner_session_ids
            .insert(identity.clone(), native::SessionId("owner-session".into()));
        expected.spawn_exec_phase.insert(
            identity.clone(),
            native::SpawnExecPhase::MembershipCommitted,
        );
        expected.pending_placed_spawn_ids.remove(&identity);
        expected.pending_placed_spawn_generations.remove(&identity);
        expected.pending_placed_spawn_fence_tokens.remove(&identity);
        expected.pending_placed_spawn_hosts.remove(&identity);
        expected
            .pending_placed_spawn_host_binding_generations
            .remove(&identity);
        expected.pending_placed_spawn_spec_digests.remove(&identity);
        expected
            .pending_placed_spawn_provision_operation_ids
            .remove(&identity);
        expected
            .pending_placed_spawn_operation_owner_session_ids
            .remove(&identity);
        expected
            .spawn_profile_authority_profile_names
            .remove(&identity);
        expected.spawn_profile_authority_models.remove(&identity);
        expected
            .spawn_profile_authority_material_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_tool_config_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_skills_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_provider_params_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_output_schema_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_resolved_spec_digests
            .remove(&identity);
        expected
            .spawn_profile_authority_external_addressable
            .remove(&identity);
        expected.topology_epoch += 1;
        assert_eq!(authority.state(), &expected);

        let mut expected_oracle = before_oracle;
        let KernelValue::Set(live) = expected_oracle
            .fields
            .get_mut(&field("live_runtime_ids"))
            .expect("live field")
        else {
            panic!("live set")
        };
        live.insert(runtime_value.clone());
        for (map, key, value) in [
            (
                "runtime_fence_tokens",
                runtime_value.clone(),
                fence_value.clone(),
            ),
            (
                "identity_to_runtime",
                identity_value.clone(),
                runtime_value.clone(),
            ),
            (
                "identity_runtime_generations",
                identity_value.clone(),
                generation_value.clone(),
            ),
            (
                "identity_runtime_fence_tokens",
                identity_value.clone(),
                fence_value.clone(),
            ),
            (
                "member_profile_names",
                identity_value.clone(),
                text("worker"),
            ),
            (
                "member_runtime_modes",
                identity_value.clone(),
                named_variant("SpawnPolicyRuntimeMode", "TurnDriven"),
            ),
            (
                "member_session_bindings",
                identity_value.clone(),
                session_value.clone(),
            ),
            (
                "member_peer_ids",
                identity_value.clone(),
                named_string("PeerId", "peer-b"),
            ),
            (
                "member_peer_endpoints",
                identity_value.clone(),
                endpoint_value("peer-b"),
            ),
            (
                "member_materialization",
                identity_value.clone(),
                named_variant("MemberMaterializationPhase", "Live"),
            ),
            (
                "current_placed_spawn_ids",
                identity_value.clone(),
                spawn_value.clone(),
            ),
            (
                "current_placed_spawn_host_binding_generations",
                identity_value.clone(),
                KernelValue::U64(1),
            ),
            (
                "current_placed_spawn_provision_operation_ids",
                identity_value.clone(),
                text("operation-second"),
            ),
            (
                "current_placed_spawn_operation_owner_session_ids",
                identity_value.clone(),
                owner_value.clone(),
            ),
            (
                "spawn_exec_phase",
                identity_value.clone(),
                named_variant("SpawnExecPhase", "MembershipCommitted"),
            ),
        ] {
            let KernelValue::Map(values) = expected_oracle
                .fields
                .get_mut(&field(map))
                .expect("map field")
            else {
                panic!("expected map {map}")
            };
            values.insert(key, value);
        }
        for map in [
            "pending_placed_spawn_ids",
            "pending_placed_spawn_generations",
            "pending_placed_spawn_fence_tokens",
            "pending_placed_spawn_hosts",
            "pending_placed_spawn_host_binding_generations",
            "pending_placed_spawn_spec_digests",
            "pending_placed_spawn_provision_operation_ids",
            "pending_placed_spawn_operation_owner_session_ids",
            "spawn_profile_authority_profile_names",
            "spawn_profile_authority_models",
            "spawn_profile_authority_material_digests",
            "spawn_profile_authority_tool_config_digests",
            "spawn_profile_authority_skills_digests",
            "spawn_profile_authority_provider_params_digests",
            "spawn_profile_authority_output_schema_digests",
            "spawn_profile_authority_resolved_spec_digests",
            "spawn_profile_authority_external_addressable",
        ] {
            let KernelValue::Map(values) = expected_oracle
                .fields
                .get_mut(&field(map))
                .expect("map field")
            else {
                panic!("expected map {map}")
            };
            values.remove(&identity_value);
        }
        expected_oracle.fields.insert(
            field("topology_epoch"),
            KernelValue::U64(expected.topology_epoch),
        );
        assert_eq!(interpreted.next_state, expected_oracle);

        // Exact ordered effects also prove that no local RequestRuntimeBinding
        // is opened: the member host owns this remote runtime binding.
        assert_eq!(
            actual.effects(),
            &[
                native::MobMachineEffect::CommitPlacedSpawnCarrier {
                    spawn_id: native::PlacedSpawnId("spawn-second".into()),
                    agent_identity: identity.clone(),
                    generation: native::Generation(0),
                    fence_token: native::FenceToken(52),
                    host: native::HostId("placed-host".into()),
                    host_binding_generation: 1,
                    spec_digest: "spec-second".into(),
                    member_session_id: native::SessionId("session-second".into()),
                    member_peer_endpoint: endpoint("peer-b"),
                    ack_engine_version: "recovery-test".into(),
                    provision_operation_id: "operation-second".into(),
                    operation_owner_session_id: native::SessionId("owner-session".into()),
                },
                native::MobMachineEffect::AppendLifecycleJournal {
                    kind: native::MobLifecycleJournalKind::MemberSpawned,
                    agent_identity: Some(identity.clone()),
                    agent_runtime_id: Some(runtime),
                    fence_token: Some(native::FenceToken(52)),
                    generation: Some(native::Generation(0)),
                    session_id: Some(native::SessionId("session-second".into())),
                },
                native::MobMachineEffect::MemberSessionBindingChanged {
                    epoch: expected.topology_epoch,
                    agent_identity: identity.clone(),
                    old_session_id: None,
                    new_session_id: Some(native::SessionId("session-second".into())),
                },
                native::MobMachineEffect::MemberPeerRegistered {
                    agent_identity: identity,
                    peer_id: native::PeerId("peer-b".into())
                },
                native::MobMachineEffect::EmitMemberLifecycleNotice {
                    kind: native::MemberLifecycleKind::Spawned
                },
            ]
        );
        let emitted = |name: &str, values: Vec<(&str, KernelValue)>| KernelEffect {
            variant: effect(name),
            fields: values
                .into_iter()
                .map(|(name, value)| (field(name), value))
                .collect(),
        };
        assert_eq!(
            interpreted.effects,
            vec![
                emitted(
                    "CommitPlacedSpawnCarrier",
                    vec![
                        ("spawn_id", spawn_value),
                        ("agent_identity", identity_value.clone()),
                        ("generation", generation_value.clone()),
                        ("fence_token", fence_value.clone()),
                        ("host", host_value),
                        ("host_binding_generation", KernelValue::U64(1)),
                        ("spec_digest", text("spec-second")),
                        ("member_session_id", session_value.clone()),
                        ("member_peer_endpoint", endpoint_value("peer-b")),
                        ("ack_engine_version", text("recovery-test")),
                        ("provision_operation_id", text("operation-second")),
                        ("operation_owner_session_id", owner_value),
                    ]
                ),
                emitted(
                    "AppendLifecycleJournal",
                    vec![
                        (
                            "kind",
                            named_variant("MobLifecycleJournalKind", "MemberSpawned")
                        ),
                        ("agent_identity", option_some(identity_value.clone())),
                        ("agent_runtime_id", option_some(runtime_value)),
                        ("fence_token", option_some(fence_value)),
                        ("generation", option_some(generation_value)),
                        ("session_id", option_some(session_value.clone())),
                    ]
                ),
                emitted(
                    "MemberSessionBindingChanged",
                    vec![
                        ("epoch", KernelValue::U64(expected.topology_epoch)),
                        ("agent_identity", identity_value.clone()),
                        ("old_session_id", KernelValue::None),
                        ("new_session_id", option_some(session_value)),
                    ]
                ),
                emitted(
                    "MemberPeerRegistered",
                    vec![
                        ("agent_identity", identity_value),
                        ("peer_id", named_string("PeerId", "peer-b")),
                    ]
                ),
                emitted(
                    "EmitMemberLifecycleNotice",
                    vec![("kind", named_variant("MemberLifecycleKind", "Spawned"))]
                ),
            ]
        );
    }

    #[test]
    fn mob_placed_recovery_refuses_member_and_host_peer_collisions() {
        let (mut authority, kernel, mut state) = setup();
        seat(&mut authority, &kernel, &mut state, "first", "peer-a", 51);
        for peer in ["peer-a", "placed-host"] {
            let (typed, interpreted) = recovery("second", peer, 52);
            let before = authority.state().clone();
            let before_oracle = state.clone();
            assert!(matches!(
                authority.apply_signal(typed),
                Err(native::MobMachineTransitionError::GuardRejected { .. })
            ));
            assert_eq!(authority.state(), &before);
            assert!(matches!(
                kernel.transition_signal(&state, &interpreted),
                Err(TransitionRefusal::NoMatchingTransition { .. })
            ));
            assert_eq!(state, before_oracle);
        }

        // Synthetic malformed public payloads are validation controls, not
        // production-reachable states or claims about recovery reachability.
        for wrong in ["missing transport", "nested foreign peer"] {
            let (_, mut interpreted) = recovery("second", "peer-b", 52);
            let KernelValue::Named { value, .. } = interpreted
                .fields
                .get_mut(&field("member_peer_endpoint"))
                .expect("endpoint")
            else {
                panic!("named endpoint")
            };
            let KernelValue::Map(fields) = value.as_mut() else {
                panic!("endpoint record")
            };
            if wrong == "missing transport" {
                fields.remove(&KernelValue::String("transport".into()));
            } else {
                fields.insert(
                    KernelValue::String("peer_id".into()),
                    KernelValue::Named {
                        type_name: NamedTypeId::parse("PeerId").expect("peer type"),
                        value: Box::new(named_string("HostId", "peer-b")),
                    },
                );
            }
            assert!(
                matches!(
                    kernel.transition_signal(&state, &interpreted),
                    Err(TransitionRefusal::InvalidSignalPayload { .. })
                ),
                "{wrong}"
            );
        }
    }
}
