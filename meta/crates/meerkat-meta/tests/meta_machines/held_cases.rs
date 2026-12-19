//! The invocation and its settlement belong to one setup instance.
use super::held::{
    HeldSetupMachineAuthority, HeldSetupMachineMutator, SetupEffect as E, SetupInput as I,
};

fn step(owner: &mut HeldSetupMachineAuthority, input: I, next: E) {
    assert_eq!(owner.apply(input).unwrap().into_effects(), vec![next]);
}

fn census(expected: u64, arrived: u64) -> I {
    I::Census {
        expected,
        arrived,
        expired: false,
        missing: false,
        ended: false,
    }
}

#[test]
fn the_complete_roster_is_required_and_copied_before_invocation() {
    let mut setup = HeldSetupMachineAuthority::new();
    let answer = I::Answer {
        expired: false,
        accepted: true,
    };
    assert!(setup.apply(answer.clone()).is_err());
    assert!(setup.apply(I::StartHost { expired: false }).is_err());
    for arrived in 0..501 {
        step(&mut setup, census(501, arrived), E::Wait);
    }
    step(&mut setup, census(501, 501), E::PrepareInventory);
    assert!(setup.apply(answer.clone()).is_err());
    step(&mut setup, I::StartHost { expired: false }, E::AskHost);
    assert!(setup.state().callback_owed);
    assert!(setup.apply(I::StartHost { expired: false }).is_err());
    step(&mut setup, answer.clone(), E::Activate);
    assert!(!setup.state().callback_owed);
    for expired in [true, false] {
        step(
            &mut setup,
            I::Poll {
                expired,
                abandoned: true,
            },
            E::Elected,
        );
    }
    assert!(setup.apply(answer).is_err());
}

#[test]
fn abandonment_and_timeout_keep_custody_until_the_only_answer() {
    for expired in [false, true] {
        for accepted in [false, true] {
            let mut setup = HeldSetupMachineAuthority::new();
            step(&mut setup, census(1, 1), E::PrepareInventory);
            step(&mut setup, I::StartHost { expired: false }, E::AskHost);
            step(
                &mut setup,
                I::Poll {
                    expired,
                    abandoned: true,
                },
                if expired { E::Deadline } else { E::CallerGone },
            );
            step(
                &mut setup,
                I::Poll {
                    expired: true,
                    abandoned: true,
                },
                E::Elected,
            );
            assert!(setup.state().callback_owed);
            let answer = I::Answer {
                expired: true,
                accepted,
            };
            step(&mut setup, answer.clone(), E::Joined);
            assert!(!setup.state().callback_owed);
            assert!(setup.apply(answer).is_err());
            step(
                &mut setup,
                I::Poll {
                    expired: true,
                    abandoned: false,
                },
                E::Elected,
            );
        }
    }
}

#[test]
fn the_invocation_point_and_return_both_consult_the_clock() {
    let mut late = HeldSetupMachineAuthority::new();
    step(&mut late, census(0, 0), E::PrepareInventory);
    step(&mut late, I::StartHost { expired: true }, E::Deadline);
    assert!(!late.state().callback_owed);
    for (expired, accepted, verdict) in [
        (true, true, E::Deadline),
        (true, false, E::Deadline),
        (false, false, E::HostRefused),
    ] {
        let mut setup = HeldSetupMachineAuthority::new();
        step(&mut setup, census(1, 1), E::PrepareInventory);
        step(&mut setup, I::StartHost { expired: false }, E::AskHost);
        step(&mut setup, I::Answer { expired, accepted }, verdict);
        assert!(!setup.state().callback_owed);
    }
}

#[test]
fn every_instruction_that_keeps_setup_open_requires_feedback() {
    // An abort can settle a waiter while the host still owes a return.
    for effect in &super::held::HeldSetupMachineState::schema().effect_dispositions {
        let name = effect.effect_variant.as_str();
        assert_eq!(
            effect.seam_classification
                == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
            matches!(name, "Wait" | "PrepareInventory" | "AskHost"),
            "{name}",
        );
    }
}

#[test]
fn loss_closes_only_an_issued_invocation_and_preserves_a_prior_cause() {
    for expired in [false, true] {
        for prior_abort in [false, true] {
            let mut setup = HeldSetupMachineAuthority::new();
            let lost = I::HostLost { expired };
            assert!(setup.apply(lost.clone()).is_err());
            step(&mut setup, census(1, 1), E::PrepareInventory);
            assert!(setup.apply(lost.clone()).is_err());
            step(&mut setup, I::StartHost { expired: false }, E::AskHost);
            if prior_abort {
                step(
                    &mut setup,
                    I::Poll {
                        expired: false,
                        abandoned: true,
                    },
                    E::CallerGone,
                );
            }
            assert!(setup.state().callback_owed);
            let effect = if prior_abort {
                E::Joined
            } else if expired {
                E::Deadline
            } else {
                E::HostInterrupted
            };
            step(&mut setup, lost.clone(), effect);
            assert!(!setup.state().callback_owed);
            assert!(setup.apply(lost).is_err());
            assert!(
                setup
                    .apply(I::Answer {
                        expired,
                        accepted: true
                    })
                    .is_err()
            );
            assert_eq!(
                setup.state().lifecycle_phase,
                super::held::SetupPhase::Aborted
            );
        }
    }
}
