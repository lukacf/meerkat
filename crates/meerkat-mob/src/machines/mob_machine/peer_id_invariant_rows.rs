//! Seeded defects of the two peer id invariants, read through recovery, and
//! the invariants' one-pass predicates against the pairwise statement.
//!
//! A peer id is the routing and authentication identity of a member. The
//! machine holds two invariants over it: one peer id is owned by one identity
//! across its generations (`member_peer_id_ownership_is_global_across_generations`),
//! and no two live members hold one peer id (`live_member_peer_ids_are_unique`).
//! The first is declared before the second and implies it, so a state with
//! two live members on one peer id is refused under the first name.

use super::*;

fn seeded_endpoint(name: &str, peer_id: &str, port: u16, key: u8) -> MemberPeerEndpoint {
    MemberPeerEndpoint::new(
        PeerName(format!("mob/worker/{name}")),
        PeerId(peer_id.to_string()),
        PeerAddress(format!("tcp://placed-member.test:{port}")),
        PeerSigningKey([key; 32]),
    )
}

/// Two placed members, each seated by a recovery signal with its own peer id.
fn two_seated_members() -> (MobMachineAuthority, AgentIdentity, AgentIdentity) {
    let host = HostId("placed-host".to_string());
    let owner = SessionId("owner-session".to_string());
    let mut authority = MobMachineAuthority::new();
    authority
        .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
            bridge_session_id: owner.clone(),
            destroy_on_owner_archive: false,
            implicit_delegation_mob: false,
        })
        .expect("recover owner");
    authority
        .apply_signal(MobMachineSignal::RecoverHostBinding {
            host_id: host.clone(),
            pubkey: PeerSigningKey([8; 32]),
            endpoint: PeerAddress("tcp://placed-host.test:4100".to_string()),
            epoch: 1,
            binding_generation: 1,
            protocol_min: 4,
            protocol_max: 4,
            engine_version: "placed-test-engine".to_string(),
            durable_sessions: true,
            autonomous_members: true,
            hard_cancel_member: true,
            tracked_input_cancel: true,
            memory_store: true,
            mcp: true,
            resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
            approval_forwarding: false,
            member_work_orders: false,
            live_endpoint: None,
        })
        .expect("recover host");
    let first = AgentIdentity::from("placed-first");
    let second = AgentIdentity::from("placed-second");
    for (name, fence, port, key) in [
        ("placed-first", 61, 4201, 3),
        ("placed-second", 62, 4202, 4),
    ] {
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId(format!("spawn-{name}")),
                agent_identity: AgentIdentity::from(name),
                agent_runtime_id: AgentRuntimeId(format!("{name}:0")),
                generation: Generation(0),
                fence_token: FenceToken(fence),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: SessionId(format!("session-{name}")),
                member_peer_endpoint: seeded_endpoint(name, &format!("{name}-peer-id"), port, key),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: format!("operation-{name}"),
                operation_owner_session_id: owner.clone(),
                member_work_orders: false,
            })
            .expect("a placed member with its own peer id recovers");
    }
    assert!(
        MobMachineAuthority::recover_from_state(authority.state().clone()).is_ok(),
        "the unseeded state recovers"
    );
    (authority, first, second)
}

fn recovery_refusal(state: MobMachineState) -> Option<String> {
    MobMachineAuthority::recover_from_state(state)
        .err()
        .map(|error| error.to_string())
}

/// Two live members hold one peer id: recovery refuses the state under the
/// ownership invariant, which is declared first.
#[test]
fn two_live_members_with_one_peer_id_are_refused_at_recovery() {
    let (authority, first, second) = two_seated_members();
    let mut seeded = authority.state().clone();
    let shared = seeded
        .member_peer_endpoints
        .get(&first)
        .expect("the first member's endpoint")
        .peer_id
        .clone();
    seeded
        .member_peer_endpoints
        .get_mut(&second)
        .expect("the second member's endpoint")
        .peer_id = shared.clone();
    seeded.member_peer_ids.insert(second, shared);
    let refusal = recovery_refusal(seeded);
    assert!(
        refusal.as_deref().is_some_and(|refusal| {
            refusal.contains("'member_peer_id_ownership_is_global_across_generations'")
        }),
        "two live members with one peer id are refused under the ownership invariant: {refusal:?}"
    );
}

/// A peer id a live member holds is also among another identity's earlier
/// endpoints: recovery refuses the state under the ownership invariant.
#[test]
fn one_peer_id_owned_across_generations_by_two_identities_is_refused_at_recovery() {
    let (authority, first, second) = two_seated_members();
    let mut seeded = authority.state().clone();
    let owned = seeded
        .member_peer_endpoints
        .get(&first)
        .expect("the first member's endpoint")
        .peer_id
        .clone();
    seeded.member_prior_peer_endpoints.insert(
        second,
        std::collections::BTreeSet::from([seeded_endpoint(
            "placed-second-earlier",
            &owned.0,
            4203,
            5,
        )]),
    );
    let refusal = recovery_refusal(seeded);
    assert!(
        refusal.as_deref().is_some_and(|refusal| {
            refusal.contains("'member_peer_id_ownership_is_global_across_generations'")
        }),
        "a peer id owned by two identities across generations is refused under the ownership \
         invariant: {refusal:?}"
    );
}

/// An authority with `members` placed members, each with its own peer id.
fn authority_with_placed_members(members: usize) -> MobMachineAuthority {
    let host = HostId("guard-host".to_string());
    let owner = SessionId("guard-owner-session".to_string());
    let mut authority = MobMachineAuthority::new();
    authority
        .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
            bridge_session_id: owner.clone(),
            destroy_on_owner_archive: false,
            implicit_delegation_mob: false,
        })
        .expect("recover owner");
    authority
        .apply_signal(MobMachineSignal::RecoverHostBinding {
            host_id: host.clone(),
            pubkey: PeerSigningKey([8; 32]),
            endpoint: PeerAddress("tcp://guard-host.test:4100".to_string()),
            epoch: 1,
            binding_generation: 1,
            protocol_min: 4,
            protocol_max: 4,
            engine_version: "guard-test-engine".to_string(),
            durable_sessions: true,
            autonomous_members: true,
            hard_cancel_member: true,
            tracked_input_cancel: true,
            memory_store: true,
            mcp: true,
            resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
            approval_forwarding: false,
            member_work_orders: false,
            live_endpoint: None,
        })
        .expect("recover host");
    for index in 0..members {
        let name = format!("guard-{index:04}");
        let mut signing_key = [3u8; 32];
        signing_key[0] = (index % 256) as u8;
        signing_key[1] = (index / 256) as u8;
        let endpoint = MemberPeerEndpoint::new(
            PeerName(format!("mob/worker/{name}")),
            PeerId(format!("{name}-peer-id")),
            PeerAddress(format!("tcp://{name}.test:4200")),
            PeerSigningKey(signing_key),
        );
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId(format!("spawn-{name}")),
                agent_identity: AgentIdentity::from(name.as_str()),
                agent_runtime_id: AgentRuntimeId(format!("{name}:0")),
                generation: Generation(0),
                fence_token: FenceToken(1_000 + index as u64),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: SessionId(format!("session-{name}")),
                member_peer_endpoint: endpoint,
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: format!("operation-{name}"),
                operation_owner_session_id: owner.clone(),
                member_work_orders: false,
            })
            .expect("a placed member with its own peer id recovers");
    }
    authority
}

/// The shortest of several passes over every invariant of `state`.
fn shortest_invariant_pass(state: &MobMachineState) -> std::time::Duration {
    (0..7)
        .map(|_| {
            let copy = state.clone();
            let started = std::time::Instant::now();
            let recovered = MobMachineAuthority::recover_from_state(copy);
            let elapsed = started.elapsed();
            assert!(recovered.is_ok(), "the seated state recovers");
            elapsed
        })
        .min()
        .expect("at least one pass")
}

/// A coarse guard on how one pass over every invariant grows with the mob.
///
/// A recovery validates every invariant once, and a test build does so after
/// every input. With four times the members a pass that reads each member
/// once costs about four times as much, and a pass that compares every pair
/// of members about sixteen times. The bound sits between the two.
///
/// The two sides are clock times measured one after the other, so a host
/// that slows down during the second measurement alone could cross the bound.
/// The pair is therefore measured up to three times and one measurement
/// under the bound passes; a pass that compares every pair is over the bound
/// every time.
#[test]
fn an_invariant_pass_over_four_times_the_members_costs_less_than_eight_times_as_much() {
    let small = authority_with_placed_members(100);
    let large = authority_with_placed_members(400);
    assert_eq!(small.state().member_peer_endpoints.len(), 100);
    assert_eq!(large.state().member_peer_endpoints.len(), 400);
    let mut measured = Vec::new();
    for _ in 0..3 {
        let small_pass = shortest_invariant_pass(small.state());
        let large_pass = shortest_invariant_pass(large.state());
        eprintln!(
            "INVARIANT-PASS 100 members {:.3} ms, 400 members {:.3} ms, ratio {:.1}",
            small_pass.as_secs_f64() * 1000.0,
            large_pass.as_secs_f64() * 1000.0,
            large_pass.as_secs_f64() / small_pass.as_secs_f64()
        );
        measured.push((small_pass, large_pass));
        if large_pass < small_pass * 8 {
            break;
        }
    }
    assert!(
        measured
            .iter()
            .any(|(small_pass, large_pass)| *large_pass < *small_pass * 8),
        "one pass over every invariant, at 100 and at 400 members, three times: {measured:?}"
    );
}

/// The pairwise statement of the ownership invariant, as it read before it
/// called a native predicate.
fn ownership_stated_pairwise(
    current: &std::collections::BTreeMap<AgentIdentity, MemberPeerEndpoint>,
    prior: &std::collections::BTreeMap<
        AgentIdentity,
        std::collections::BTreeSet<MemberPeerEndpoint>,
    >,
) -> bool {
    current.iter().all(|(identity, endpoint)| {
        MobMachineAuthority::mob_machine_member_peer_id_available_for_identity(
            current, prior, identity, endpoint,
        )
    }) && prior.iter().all(|(identity, endpoints)| {
        endpoints.iter().all(|endpoint| {
            MobMachineAuthority::mob_machine_member_peer_id_available_for_identity(
                current, prior, identity, endpoint,
            )
        })
    })
}

/// The pairwise statement of the uniqueness invariant, as it read before.
fn uniqueness_stated_pairwise(
    current: &std::collections::BTreeMap<AgentIdentity, MemberPeerEndpoint>,
) -> bool {
    current.iter().all(|(identity, endpoint)| {
        current.iter().all(|(other, other_endpoint)| {
            identity == other || endpoint.peer_id != other_endpoint.peer_id
        })
    })
}

/// Every assignment of a current endpoint (none, or one of two peer ids) and
/// of earlier endpoints (any subset of the two peer ids) to three identities:
/// the one-pass predicates answer what the pairwise statements answer.
#[test]
fn the_one_pass_peer_id_predicates_answer_what_the_pairwise_statements_answer() {
    let identities = ["a", "b", "c"].map(AgentIdentity::from);
    let peer_ids = ["peer-x", "peer-y"];
    // Per identity: 3 choices of current endpoint, 4 subsets of earlier ones.
    let choices_per_identity = 3 * 4;
    let mut refused_by_ownership = 0usize;
    let mut refused_by_uniqueness = 0usize;
    let mut cases = 0usize;
    for case in 0..choices_per_identity * choices_per_identity * choices_per_identity {
        let mut current = std::collections::BTreeMap::new();
        let mut prior = std::collections::BTreeMap::new();
        let mut rest = case;
        for (slot, identity) in identities.iter().enumerate() {
            let choice = rest % choices_per_identity;
            rest /= choices_per_identity;
            let (current_choice, prior_choice) = (choice % 3, choice / 3);
            if current_choice > 0 {
                current.insert(
                    identity.clone(),
                    seeded_endpoint(
                        &format!("current-{slot}"),
                        peer_ids[current_choice - 1],
                        4300,
                        7,
                    ),
                );
            }
            let earlier: std::collections::BTreeSet<_> = peer_ids
                .iter()
                .enumerate()
                .filter(|(bit, _)| prior_choice & (1 << bit) != 0)
                .map(|(bit, peer_id)| {
                    seeded_endpoint(&format!("earlier-{slot}-{bit}"), peer_id, 4400, 9)
                })
                .collect();
            if !earlier.is_empty() {
                prior.insert(identity.clone(), earlier);
            }
        }
        let ownership =
            MobMachineAuthority::mob_machine_member_peer_id_ownership_is_global(&current, &prior);
        let uniqueness = MobMachineAuthority::mob_machine_live_member_peer_ids_are_unique(&current);
        assert_eq!(
            ownership,
            ownership_stated_pairwise(&current, &prior),
            "ownership, current {current:?}, earlier {prior:?}"
        );
        assert_eq!(
            uniqueness,
            uniqueness_stated_pairwise(&current),
            "uniqueness, current {current:?}"
        );
        assert!(
            uniqueness || !ownership,
            "ownership implies uniqueness, current {current:?}, earlier {prior:?}"
        );
        refused_by_ownership += usize::from(!ownership);
        refused_by_uniqueness += usize::from(!uniqueness);
        cases += 1;
    }
    assert_eq!(cases, 1728);
    assert!(refused_by_uniqueness > 0 && refused_by_ownership > refused_by_uniqueness);
    assert!(
        refused_by_ownership < cases,
        "some assignments satisfy both"
    );
}
