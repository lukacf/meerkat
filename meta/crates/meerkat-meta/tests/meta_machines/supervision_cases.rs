use super::start::{
    ModuleStartMachineAuthority as Owner, ModuleStartMachineMutator,
    ModuleStartMachineState as State, StartEffect as E, StartInput as I, StartPhase as Phase,
};

pub(super) fn schema() -> meerkat_machine_schema::MachineSchema {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{
        InputFieldDomain, InputFieldDomainKind, MachineTlcModel, MachineTlcProfile,
        MachineTlcStateLimits,
    };
    let mut schema = State::schema();
    for variant in ["Always", "OnFailure"] {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(variant).unwrap(),
            field: FieldId::parse("report_limit").unwrap(),
            domain: InputFieldDomainKind::CiValues([1, 3].into_iter().collect()),
        });
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(variant).unwrap(),
            field: FieldId::parse("retries").unwrap(),
            domain: InputFieldDomainKind::CiValues([0, 1, 2].into_iter().collect()),
        });
    }
    schema.tlc_model = Some(MachineTlcModel {
        ci: MachineTlcProfile {
            named_values: Default::default(),
        },
        deep: MachineTlcProfile {
            named_values: Default::default(),
        },
        ci_limits: MachineTlcStateLimits {
            step_limit: 12,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    });
    schema
}

fn step(owner: &mut Owner, input: I) -> Vec<E> {
    owner.apply(input).unwrap().into_effects()
}

fn admitted() -> Owner {
    let mut owner = Owner::new();
    assert_eq!(
        step(&mut owner, I::Inspect { retained: false }),
        [E::ReadPolicy]
    );
    owner
}

#[test]
fn even_a_fresh_request_must_observe_cleanup_before_its_first_attempt() {
    let mut owner = Owner::new();
    for mode in [
        I::Probe,
        I::Once,
        I::OnFailure {
            retries: 1,
            report_limit: 2,
        },
        I::Always {
            retries: 1,
            report_limit: 2,
        },
    ] {
        assert!(owner.apply(mode).is_err());
    }
    assert_eq!(
        step(&mut owner, I::Inspect { retained: true }),
        [E::CleanupBlocked]
    );
    assert_eq!(owner.state().start_phase, Phase::Blocked);
    assert_eq!(owner.state().attempt, 0);
    assert!(owner.apply(I::Inspect { retained: false }).is_err());
    assert!(owner.apply(I::Once).is_err());
    assert!(owner.apply(I::Ready).is_err());
    assert!(owner.apply(I::Published).is_err());
    let mut next = admitted();
    assert!(next.apply(I::Inspect { retained: false }).is_err());
    assert_eq!(step(&mut next, I::Once), [E::Starting, E::Spawn]);
}

#[test]
fn the_attempt_budget_is_shared_across_success_failure_and_backoff() {
    let mut owner = admitted();
    assert_eq!(
        step(
            &mut owner,
            I::Always {
                retries: 2,
                report_limit: 3
            }
        ),
        [E::Starting, E::Spawn]
    );
    assert_eq!(
        step(&mut owner, I::Ready),
        [E::Healthy, E::Restarting, E::EndAttempt]
    );
    assert!(owner.apply(I::Waited).is_err());
    assert_eq!(step(&mut owner, I::AttemptStopped), [E::Wait]);
    assert_eq!(step(&mut owner, I::Waited), [E::Spawn]);
    assert_eq!(
        step(&mut owner, I::AttemptFailed),
        [E::Failed, E::Restarting, E::Wait]
    );
    assert_eq!(step(&mut owner, I::Waited), [E::Spawn]);
    assert_eq!(owner.state().attempt, 3);
    assert_eq!(
        step(&mut owner, I::AttemptFailed),
        [E::Failed, E::Stopped, E::Reject]
    );
    assert_eq!(owner.state().start_phase, Phase::Refused);
    assert!(owner.apply(I::Waited).is_err());
}

#[test]
fn only_real_retirement_can_release_a_replacement() {
    for mode in [
        I::Probe,
        I::Once,
        I::OnFailure {
            retries: 1,
            report_limit: 3,
        },
    ] {
        let mut owner = admitted();
        step(&mut owner, mode);
        assert_eq!(step(&mut owner, I::Ready), [E::CheckPrior]);
        assert_eq!(step(&mut owner, I::Prior { present: true }), [E::EndPrior]);
        assert!(owner.apply(I::Published).is_err());
        assert_eq!(
            step(&mut owner, I::PriorStillOwned),
            [E::Failed, E::Discard { replacement: true }]
        );
        assert!(owner.apply(I::PriorReleased).is_err());
        assert_eq!(step(&mut owner, I::DiscardSettled), [E::Stopped, E::Reject]);
        assert!(owner.apply(I::Published).is_err());
    }
}

#[test]
fn a_ready_line_cannot_be_reused_after_an_unconfirmed_stop() {
    let mut owner = admitted();
    step(
        &mut owner,
        I::Always {
            retries: 1,
            report_limit: 3,
        },
    );
    step(&mut owner, I::Ready);
    assert_eq!(
        step(&mut owner, I::AttemptStillOwned),
        [E::Failed, E::Discard { replacement: false }]
    );
    assert!(owner.apply(I::Waited).is_err());
    assert!(owner.apply(I::Prior { present: false }).is_err());
    assert!(owner.apply(I::Published).is_err());
    assert_eq!(step(&mut owner, I::DiscardSettled), [E::Stopped, E::Reject]);
    assert_eq!(owner.state().start_phase, Phase::Refused);

    let mut retry = admitted();
    step(
        &mut retry,
        I::OnFailure {
            retries: 2,
            report_limit: 3,
        },
    );
    assert_eq!(
        step(&mut retry, I::CleanupOutstanding),
        [E::Failed, E::Stopped, E::Reject]
    );
    assert!(retry.apply(I::Waited).is_err());
    assert!(retry.apply(I::Ready).is_err());
}

#[test]
fn every_installation_path_uses_one_consumer() {
    let startup = include_str!("../../src/runtime/bootstrap.rs");
    let supervisor = include_str!("../../src/runtime/supervisor.rs");
    for src in [startup, supervisor] {
        assert!(src.contains(".supervise_module_start("));
        assert!(!src.contains("attempts <="));
        assert!(!src.contains("should_restart"));
    }
    assert_eq!(supervisor.matches("ModuleHealthTransition {").count(), 1);
    assert_eq!(supervisor.matches("module_uses_mcp(").count(), 1);
    assert_eq!(supervisor.matches("self.loaded.insert(").count(), 1);
    assert_eq!(
        supervisor
            .matches("self.retained.unconfirmed_child(")
            .count(),
        1
    );
    assert_eq!(
        supervisor
            .matches("Effect::ReadPolicy => start_request(")
            .count(),
        1
    );
    assert!(!startup.contains("loaded_modules.insert("));
}

#[test]
fn the_next_attempt_must_be_representable_in_the_report() {
    let mut owner = admitted();
    assert!(
        owner
            .apply(I::Always {
                retries: 1,
                report_limit: 0
            })
            .is_err()
    );
    step(
        &mut owner,
        I::Always {
            retries: u32::MAX.into(),
            report_limit: 1,
        },
    );
    assert_eq!(
        step(&mut owner, I::AttemptFailed),
        [E::Failed, E::Stopped, E::Reject]
    );
}

#[test]
fn every_installation_instruction_requires_a_result() {
    // Only observations for the report and the final receipts can be one-way.
    for effect in &State::schema().effect_dispositions {
        let name = effect.effect_variant.as_str();
        assert_eq!(
            effect.seam_classification
                == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
            !matches!(
                name,
                "Starting"
                    | "Healthy"
                    | "Failed"
                    | "Restarting"
                    | "Stopped"
                    | "Accept"
                    | "Reject"
                    | "CleanupBlocked"
            ),
            "{name}",
        );
    }
}
