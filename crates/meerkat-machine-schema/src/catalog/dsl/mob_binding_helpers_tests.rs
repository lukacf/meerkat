//! Conformance to the pre-symbolic native implementations (main 8369166ec8).
use super::*;

fn legacy_active(
    member_placement: &std::collections::BTreeMap<AgentIdentity, HostId>,
    current_binding_generations: &std::collections::BTreeMap<AgentIdentity, u64>,
    host_bind_phase: &std::collections::BTreeMap<HostId, HostBindPhase>,
    host_binding_generations: &std::collections::BTreeMap<HostId, u64>,
    agent_identity: &AgentIdentity,
) -> bool {
    let Some(host) = member_placement.get(agent_identity) else {
        return false;
    };
    host_bind_phase.get(host) == Some(&HostBindPhase::Bound)
        && current_binding_generations
            .get(agent_identity)
            .is_some_and(|generation| {
                *generation > 0 && host_binding_generations.get(host) == Some(generation)
            })
}

fn legacy_revoked(
    member_placement: &std::collections::BTreeMap<AgentIdentity, HostId>,
    current_binding_generations: &std::collections::BTreeMap<AgentIdentity, u64>,
    host_bind_phase: &std::collections::BTreeMap<HostId, HostBindPhase>,
    confirmed_revocations: &std::collections::BTreeSet<HostBindingGenerationTombstone>,
    agent_identity: &AgentIdentity,
) -> bool {
    let Some(host) = member_placement.get(agent_identity) else {
        return false;
    };
    let Some(generation) = current_binding_generations.get(agent_identity) else {
        return false;
    };
    *generation > 0
        && host_bind_phase.get(host) != Some(&HostBindPhase::Bound)
        && confirmed_revocations.contains(&HostBindingGenerationTombstone {
            host_id: host.clone(),
            binding_generation: *generation,
        })
}

#[test]
fn symbolic_binding_helpers_match_the_original_native_implementations() {
    use std::collections::{BTreeMap, BTreeSet};
    let identity = AgentIdentity::from("member.a");
    let other = AgentIdentity::from("member.b");
    let a = HostId::from("host.a");
    let b = HostId::from("host.b");
    let generations = [None, Some(0), Some(1), Some(2), Some(u64::MAX)];
    let phases = [
        None,
        Some(HostBindPhase::Requested),
        Some(HostBindPhase::Bound),
    ];
    let tombstones = [
        (a.clone(), 0),
        (a.clone(), 1),
        (a.clone(), 2),
        (b.clone(), 1),
        (b.clone(), u64::MAX),
    ];
    let mut checked = 0;
    let mut active_count = 0;
    let mut revoked_count = 0;
    let mut neither_count = 0;
    let mut zero_generation_refusals = 0;
    for host in [None, Some(a.clone()), Some(b.clone())] {
        let mut placement = BTreeMap::from([(other.clone(), b.clone())]);
        placement.extend(host.map(|host| (identity.clone(), host)));
        for generation in generations {
            let mut current = BTreeMap::from([(other.clone(), 2)]);
            current.extend(generation.map(|value| (identity.clone(), value)));
            for phase_a in phases {
                for phase_b in phases {
                    let mut phase = BTreeMap::new();
                    phase.extend(phase_a.map(|value| (a.clone(), value)));
                    phase.extend(phase_b.map(|value| (b.clone(), value)));
                    for generation_a in generations {
                        for generation_b in generations {
                            let mut host_generations = BTreeMap::new();
                            host_generations.extend(generation_a.map(|value| (a.clone(), value)));
                            host_generations.extend(generation_b.map(|value| (b.clone(), value)));
                            for mask in 0..(1 << tombstones.len()) {
                                let revoked: BTreeSet<_> = tombstones
                                    .iter()
                                    .enumerate()
                                    .filter(|(i, _)| mask & (1 << i) != 0)
                                    .map(|(_, (host, generation))| HostBindingGenerationTombstone {
                                        host_id: host.clone(),
                                        binding_generation: *generation,
                                    })
                                    .collect();
                                for target in [&identity, &other] {
                                    let active = MobMachineAuthority::mob_machine_placed_carrier_binding_active(&placement, &current, &phase, &host_generations, target);
                                    let confirmed = MobMachineAuthority::mob_machine_placed_carrier_binding_confirmed_revoked(&placement, &current, &phase, &revoked, target);
                                    assert_eq!(
                                        active,
                                        legacy_active(
                                            &placement,
                                            &current,
                                            &phase,
                                            &host_generations,
                                            target
                                        )
                                    );
                                    assert_eq!(
                                        confirmed,
                                        legacy_revoked(
                                            &placement, &current, &phase, &revoked, target
                                        )
                                    );
                                    if current.get(target) == Some(&0)
                                        && placement.get(target).is_some_and(|host| {
                                            phase.get(host) != Some(&HostBindPhase::Bound)
                                                && revoked.contains(
                                                    &HostBindingGenerationTombstone {
                                                        host_id: host.clone(),
                                                        binding_generation: 0,
                                                    },
                                                )
                                        })
                                    {
                                        assert!(
                                            !confirmed,
                                            "zero generation alone refuses revocation"
                                        );
                                        zero_generation_refusals += 1;
                                    }
                                    assert!(!(active && confirmed));
                                    active_count += usize::from(active);
                                    revoked_count += usize::from(confirmed);
                                    neither_count += usize::from(!active && !confirmed);
                                    checked += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 216_000);
    assert!(active_count > 0 && revoked_count > 0 && neither_count > 0);
    assert!(zero_generation_refusals > 0);
}
