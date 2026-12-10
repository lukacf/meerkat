//! Rows for the MobMachine verdict on a peer wake ask.
//!
//! A sender in another process that finds nothing listening at a member's
//! address asks the member's mob to make the member ready. The mob's shell
//! hands the machine two facts: the member the ask's recipient is, and the
//! peer id of the key the ask's signature was verified with.
//! `ResolvePeerWakeAdmission` answers whether an external peer edge of that
//! member names that signer. The verdict is the only effect and changes no
//! state; the wake a linked ask leads to is `WakeMember`'s own verdict. A mob
//! that is not running wakes nobody, so the ask has no arm there. These rows
//! drive the schema crate's own instantiation of the machine.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AgentIdentity, ExternalPeerEdge, ExternalPeerEndpoint, ExternalPeerKey, MobMachineAuthority,
    MobMachineEffect, MobMachineInput, MobMachineMutator, MobMachineSignal, MobPhase, PeerAddress,
    PeerId, PeerName, PeerSigningKey, PlacedCompletionLifecycleIntentKind,
};

type Authority = MobMachineAuthority;

/// The external peer edge of `local` to the peer `peer`, with its key.
fn external_edge(local: &str, peer: &str) -> (ExternalPeerKey, ExternalPeerEdge) {
    let endpoint = ExternalPeerEndpoint {
        name: PeerName::from(format!("{peer}-name")),
        peer_id: PeerId(peer.to_string()),
        address: PeerAddress::from(format!("tcp://127.0.0.1:9/{peer}")),
        signing_key: PeerSigningKey([7; 32]),
    };
    let key = ExternalPeerKey::new(AgentIdentity::from(local), endpoint.name.clone());
    (
        key,
        ExternalPeerEdge::new(AgentIdentity::from(local), endpoint),
    )
}

/// Give the machine the edge of `local` to `peer`, as a resume recovers it.
fn wire(authority: &mut Authority, local: &str, peer: &str) {
    let (key, edge) = external_edge(local, peer);
    authority
        .apply_signal(MobMachineSignal::RecoverExternalPeerWiring { key, edge })
        .expect("the edge is recovered");
}

/// Take the edge of `local` to `peer` away again.
fn unwire(authority: &mut Authority, local: &str, peer: &str) {
    let (key, _) = external_edge(local, peer);
    authority
        .apply_signal(MobMachineSignal::RecoverExternalPeerUnwire { key })
        .expect("the edge is removed");
}

fn ask(member: &str, signer: &str) -> MobMachineInput {
    MobMachineInput::ResolvePeerWakeAdmission {
        agent_identity: AgentIdentity::from(member),
        signer_peer_id: PeerId(signer.to_string()),
    }
}

/// The machine's verdict on an ask of `signer` for `member`. The verdict is
/// the only effect, echoes the two facts it was decided on, and changes no
/// state.
fn linked(authority: &mut Authority, member: &str, signer: &str) -> bool {
    let before = authority.state().clone();
    let transition = MobMachineMutator::apply(authority, ask(member, signer))
        .unwrap_or_else(|error| panic!("an ask of {signer} for {member} has one arm: {error}"));
    let effects = transition.effects().to_vec();
    assert_eq!(
        authority.state(),
        &before,
        "an ask of {signer} for {member} changes no state"
    );
    match effects.as_slice() {
        [
            MobMachineEffect::PeerWakeAdmissionResolved {
                agent_identity,
                signer_peer_id,
                linked,
            },
        ] => {
            assert_eq!(
                (agent_identity.0.as_str(), signer_peer_id.0.as_str()),
                (member, signer),
                "the verdict echoes the facts it was decided on"
            );
            *linked
        }
        other => panic!("the verdict is the only effect of an ask: {other:?}"),
    }
}

/// Take a machine into `phase` the way a mob in that phase gets there.
fn enter(authority: &mut Authority, phase: MobPhase) {
    let (intent, input) = match phase {
        MobPhase::Running => return,
        MobPhase::Stopped => (
            PlacedCompletionLifecycleIntentKind::Stop,
            MobMachineInput::Stop,
        ),
        MobPhase::Completed => (
            PlacedCompletionLifecycleIntentKind::Complete,
            MobMachineInput::Complete,
        ),
        MobPhase::Destroyed => (
            PlacedCompletionLifecycleIntentKind::Destroy,
            MobMachineInput::Destroy,
        ),
    };
    MobMachineMutator::apply(
        authority,
        MobMachineInput::BeginPlacedCompletionLifecycleQuiesce { intent },
    )
    .expect("begin the lifecycle quiesce");
    MobMachineMutator::apply(authority, input).expect("enter the phase");
    assert_eq!(authority.state().lifecycle_phase, phase);
}

/// A signer is linked to a member only by an external peer edge of THAT
/// member that names it: an edge of another member, a peer no edge names
/// and an identity that holds no edge are not linked.
#[test]
fn a_signer_is_linked_only_by_an_edge_of_that_member_that_names_it() {
    let mut authority = Authority::new();
    wire(&mut authority, "a1", "peer-x");
    wire(&mut authority, "a2", "peer-y");

    for (member, signer, expected) in [
        ("a1", "peer-x", true),
        ("a2", "peer-y", true),
        // The edge exists, on another member.
        ("a1", "peer-y", false),
        ("a2", "peer-x", false),
        // No edge names the signer.
        ("a1", "peer-z", false),
        // The identity holds no edge at all.
        ("nobody", "peer-x", false),
    ] {
        assert_eq!(
            linked(&mut authority, member, signer),
            expected,
            "an ask of {signer} for {member}"
        );
    }
}

/// A member with two edges links both signers, and an edge that was taken
/// away links nobody any more.
#[test]
fn an_edge_that_is_gone_links_nobody() {
    let mut authority = Authority::new();
    wire(&mut authority, "a1", "peer-x");
    wire(&mut authority, "a1", "peer-y");
    assert!(linked(&mut authority, "a1", "peer-x"));
    assert!(linked(&mut authority, "a1", "peer-y"));

    unwire(&mut authority, "a1", "peer-x");
    assert!(
        !linked(&mut authority, "a1", "peer-x"),
        "the signer of a removed edge is not linked"
    );
    assert!(
        linked(&mut authority, "a1", "peer-y"),
        "the other edge still links its signer"
    );
}

/// A mob that is not running answers no ask: the input has no arm in any
/// other phase, also for a signer an edge names, and nothing changes.
#[test]
fn a_mob_that_is_not_running_answers_no_ask() {
    for phase in [MobPhase::Stopped, MobPhase::Completed, MobPhase::Destroyed] {
        let mut authority = Authority::new();
        wire(&mut authority, "a1", "peer-x");
        enter(&mut authority, phase);
        let before = authority.state().clone();
        let refused = MobMachineMutator::apply(&mut authority, ask("a1", "peer-x"));
        assert!(
            refused.is_err(),
            "an ask has no arm in {phase:?}: {:?}",
            refused.map(|transition| transition.effects().to_vec())
        );
        assert_eq!(
            authority.state(),
            &before,
            "a refused ask in {phase:?} changes no state"
        );
    }
}
