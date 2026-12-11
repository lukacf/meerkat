//! The member work orders part of a member host's capability contract.
//!
//! A placed spawn that requires member work orders is admitted only on a host
//! that declared them, and MobMachine records the member
//! (`placed_members_with_work_orders`). From then on the host must go on
//! declaring them for as long as that member is placed there: MobMachine
//! refuses a bind, a rebind and a capability refresh that drop the
//! declaration (`member_work_orders_contract_preserved`). This module is the
//! shell's reading of the same rule. It is asked before MobMachine is, so
//! that the caller is told which capability the host no longer declares
//! instead of being told that a transition was refused.
//!
//! It is asked apart from the tracked-turn contract
//! (`enforce_host_capability_contract`) because a violation costs something
//! else at the periodic status poll: a host that lost its tracked-turn
//! contract ends the actor there, a host that no longer declares member work
//! orders does not. Its recorded declaration stays, the poll's observation
//! fails with the violation for as long as it lasts, and the mob runs on, so
//! the member can be retired, which ends the requirement.

use super::*;

/// The capability's name in [`MobError::HostCapabilityContractViolation`].
pub(super) const MEMBER_WORK_ORDERS_CAPABILITY: &str = "member_work_orders";

/// `Ok` when `capabilities` keeps the member work orders declaration that the
/// members placed on `host_id` were admitted under, or when none was.
pub(super) fn enforce_member_work_orders_contract(
    state: &mob_dsl::MobMachineState,
    host_id: &mob_dsl::HostId,
    capabilities: &crate::runtime::handle::HostCapabilityReport,
) -> Result<(), MobError> {
    if capabilities.member_work_orders {
        return Ok(());
    }
    let required = state
        .placed_members_with_work_orders
        .iter()
        .any(|identity| state.member_placement.get(identity) == Some(host_id));
    if !required {
        return Ok(());
    }
    Err(MobError::HostCapabilityContractViolation {
        host_id: host_id.as_str().to_string(),
        missing: vec![MEMBER_WORK_ORDERS_CAPABILITY.to_string()],
    })
}

/// What the remote spawn opener answers when MobMachine refused the spawn.
///
/// A denial arm accepts the opener's input, changes nothing and emits its
/// verdict: the typed admission kind for the placement, portability and
/// capability denials it was released with, and an effect of its own for a
/// host that did not declare member work orders. `None` when the transition
/// carries neither.
pub(super) fn remote_spawn_refusal(effects: &[mob_dsl::MobMachineEffect]) -> Option<MobError> {
    effects.iter().find_map(|effect| match effect {
        mob_dsl::MobMachineEffect::SpawnMemberAdmissionResolved { admission } => {
            Some(MobError::SpawnMemberAdmissionDenied {
                admission: *admission,
            })
        }
        mob_dsl::MobMachineEffect::SpawnMemberWorkOrdersNotDeclared { host_id, .. } => {
            Some(MobError::MemberWorkOrdersNotDeclared {
                host_id: host_id.as_str().to_string(),
            })
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(member_work_orders: bool) -> crate::runtime::handle::HostCapabilityReport {
        crate::runtime::handle::HostCapabilityReport {
            protocol_min: 4,
            protocol_max: 4,
            engine_version: "test".to_string(),
            durable_sessions: true,
            autonomous_members: true,
            hard_cancel_member: true,
            tracked_input_cancel: true,
            memory_store: false,
            mcp: false,
            resolvable_providers: std::collections::BTreeSet::new(),
            approval_forwarding: false,
            member_work_orders,
            live_endpoint: None,
        }
    }

    fn host(name: &str) -> mob_dsl::HostId {
        mob_dsl::HostId(name.to_string())
    }

    fn member(name: &str) -> mob_dsl::AgentIdentity {
        mob_dsl::AgentIdentity(name.to_string())
    }

    /// A state in which each `(member, host, admitted with the requirement)`
    /// is placed.
    fn placements(members: &[(&str, &str, bool)]) -> mob_dsl::MobMachineState {
        let mut state = mob_dsl::MobMachineAuthority::new().state().clone();
        for (identity, on, required) in members {
            state.member_placement.insert(member(identity), host(on));
            if *required {
                state
                    .placed_members_with_work_orders
                    .insert(member(identity));
            }
        }
        state
    }

    #[test]
    fn a_host_that_stops_declaring_member_work_orders_violates_the_contract_of_a_member_admitted_under_it()
     {
        let state = placements(&[("worker", "host-b", true)]);
        let violation =
            enforce_member_work_orders_contract(&state, &host("host-b"), &report(false))
                .expect_err(
                    "the host no longer declares what the placed member was admitted under",
                );
        assert!(
            matches!(
                &violation,
                MobError::HostCapabilityContractViolation { host_id, missing }
                    if host_id == "host-b" && missing == &vec!["member_work_orders".to_string()]
            ),
            "the violation names the host and the capability: {violation:?}"
        );
    }

    #[test]
    fn a_host_that_declares_member_work_orders_keeps_the_contract() {
        let state = placements(&[("worker", "host-b", true)]);
        enforce_member_work_orders_contract(&state, &host("host-b"), &report(true))
            .expect("a host that declares member work orders keeps the contract");
    }

    #[test]
    fn a_host_may_stop_declaring_member_work_orders_when_no_member_placed_there_was_admitted_under_it()
     {
        // Each state is built inside the loop: an array of whole machine
        // states is larger than a test's stack frame should hold.
        let cases: [(&str, &[(&str, &str, bool)]); 3] = [
            ("no member is placed anywhere", &[]),
            (
                "the member placed there requires nothing",
                &[("worker", "host-b", false)],
            ),
            (
                "the member admitted under the declaration is placed on another host",
                &[("worker", "host-c", true), ("other", "host-b", false)],
            ),
        ];
        for (case, members) in cases {
            let state = placements(members);
            enforce_member_work_orders_contract(&state, &host("host-b"), &report(false))
                .unwrap_or_else(|violation| panic!("{case}: {violation:?}"));
        }
    }

    #[test]
    fn the_refusal_for_a_host_that_did_not_declare_member_work_orders_is_answered_typed() {
        let refusal = remote_spawn_refusal(&[
            mob_dsl::MobMachineEffect::SpawnMemberWorkOrdersNotDeclared {
                agent_identity: member("worker"),
                host_id: host("host-b"),
            },
        ])
        .expect("the opener's refusal is read from the effect");
        assert!(
            matches!(
                &refusal,
                MobError::MemberWorkOrdersNotDeclared { host_id } if host_id == "host-b"
            ),
            "the refusal names the host: {refusal:?}"
        );
        assert_eq!(
            refusal.to_string(),
            "host 'host-b' did not declare member work orders, which the placed spawn requires"
        );
    }

    #[test]
    fn an_admission_denial_keeps_its_typed_kind_and_a_transition_without_a_verdict_is_no_refusal() {
        let denial =
            remote_spawn_refusal(&[mob_dsl::MobMachineEffect::SpawnMemberAdmissionResolved {
                admission: mob_dsl::MobSpawnMemberAdmissionKind::HostNotBound,
            }])
            .expect("an admission verdict is a refusal at the remote opener");
        assert!(
            matches!(
                &denial,
                MobError::SpawnMemberAdmissionDenied {
                    admission: mob_dsl::MobSpawnMemberAdmissionKind::HostNotBound
                }
            ),
            "{denial:?}"
        );
        assert!(remote_spawn_refusal(&[]).is_none());
    }
}
