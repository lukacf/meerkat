//! Exercise the actual generated recovered-state checks, independently of the
//! native exclusivity refuter and the TLA renderer.
use super::*;

#[test]
fn kickoff_phase_recovery_rejects_only_the_same_identity_overlap() {
    let identities = [
        AgentIdentity::from("member.a"),
        AgentIdentity::from("member.b"),
    ];
    let mut accepted = 0;
    let mut rejected = 0;
    for bits in 0u8..64 {
        let member = |set: usize, key: usize| bits & (1 << (2 * set + key)) != 0;
        let expected = (0..2).all(|key| !member(0, key) || (!member(1, key) && !member(2, key)));
        let mut state = MobMachineAuthority::new().state().clone();
        for (key, identity) in identities.iter().enumerate() {
            if member(0, key) {
                state.member_kickoff_starting.insert(identity.clone());
            }
            if member(1, key) {
                state.member_kickoff_pending.insert(identity.clone());
            }
            if member(2, key) {
                state.member_kickoff_cancelled.insert(identity.clone());
            }
        }
        match MobMachineAuthority::recover_from_state(state) {
            Ok(_) => {
                assert!(expected, "bits {bits}");
                accepted += 1;
            }
            Err(error) => {
                assert!(!expected, "bits {bits}: {error}");
                assert!(
                    matches!(
                        error,
                        MobMachineTransitionError::RecoveredStateInvariantRejected {
                            invariant: "kickoff_starting_excludes_pending_and_cancelled",
                            ..
                        }
                    ),
                    "unexpected recovery failure for bits {bits}: {error}"
                );
                rejected += 1;
            }
        }
    }
    assert_eq!((accepted, rejected), (25, 39));
}
