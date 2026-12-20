use super::registration::{
    AnnouncementRegistrationMachineMutator, AnnouncementRegistrationMachineState as State, Owner,
    RegistrationEffect as E, RegistrationInput as I, RegistrationPhase as Phase,
};

pub(super) fn schema() -> meerkat_machine_schema::MachineSchema {
    use meerkat_machine_schema::identity::{FieldId, InputVariantId};
    use meerkat_machine_schema::{
        InputFieldDomain, InputFieldDomainKind, MachineTlcModel, MachineTlcProfile,
        MachineTlcStateLimits,
    };
    let mut schema = State::schema();
    let phase = &schema.state.phase;
    let variants: Vec<_> = phase
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect();
    schema
        .named_types
        .push(meerkat_machine_schema::NamedTypeBinding::string_enum(
            &phase.name,
            &variants,
        ));
    for command in ["Begin", "Observe"] {
        schema.input_field_domains.push(InputFieldDomain {
            input: InputVariantId::parse(command).unwrap(),
            field: FieldId::parse("expected").unwrap(),
            domain: InputFieldDomainKind::CiValues([0, 1, 2, 3, 4].into_iter().collect()),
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
            step_limit: 7,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    });
    schema
}

fn step(owner: &mut Owner, input: I) -> E {
    owner
        .step(input)
        .expect("one instruction from the registration owner")
}

fn begin(owner: &mut Owner) {
    let expected = owner.state().revision;
    assert_eq!(step(owner, I::Begin { expected }), E::Edit);
}

#[test]
fn the_registration_receipt_owns_cas_no_op_and_kind() {
    for (create, template, source) in [
        (I::Subscribe, false, false),
        (I::Declare, true, false),
        (I::Collect, false, true),
    ] {
        let mut owner = Owner::new();
        assert_eq!(step(&mut owner, I::Begin { expected: 1 }), E::Missing);
        assert_eq!(step(&mut owner, create), E::Created);
        assert_eq!(owner.state().revision, 1);
        assert_eq!(step(&mut owner, I::Observe { expected: 1 }), E::Current);
        assert_eq!(step(&mut owner, I::Observe { expected: 0 }), E::Stale);
        assert_eq!(owner.state().generation, u64::from(source));
        assert_eq!(step(&mut owner, I::Begin { expected: 0 }), E::Stale);
        assert!(owner.apply(I::Pause { via_parent: false }).is_err());
        begin(&mut owner);
        assert_eq!(
            step(&mut owner, I::Pause { via_parent: false }),
            E::Paused {
                cascade: template,
                clear_parent_pause: !template && !source
            }
        );
        let mut owner = Owner::recover_from_state(owner.state().clone()).unwrap();
        begin(&mut owner);
        assert_eq!(
            step(&mut owner, I::Pause { via_parent: false }),
            E::Unchanged
        );
        assert_eq!(owner.state().revision, 2);
        begin(&mut owner);
        assert_eq!(step(&mut owner, I::Reconfigure), E::Configured);
        assert_eq!(owner.state().registration_phase, Phase::Paused);
        begin(&mut owner);
        assert_eq!(
            step(&mut owner, I::Resume { via_parent: false }),
            E::Renewed {
                cascade: template,
                clear_parent_pause: !template && !source
            }
        );
        assert_eq!(owner.state().revision, 4);
        begin(&mut owner);
        if source {
            assert!(owner.apply(I::Cancel).is_err());
            assert_eq!(step(&mut owner, I::Rebaseline), E::ResetCursor);
            begin(&mut owner);
            assert_eq!(step(&mut owner, I::ReplaceGeneration), E::Created);
            assert_eq!(owner.state().generation, 2);
            begin(&mut owner);
            assert_eq!(step(&mut owner, I::Finish), E::EndSource);
            assert_eq!(step(&mut owner, I::Begin { expected: 0 }), E::HasEnded);
            assert_eq!(step(&mut owner, I::Collect), E::Created);
            assert_eq!(owner.state().generation, 3);
            assert_eq!(step(&mut owner, I::SourceGone), E::EndSource);
        } else {
            assert!(owner.apply(I::Finish).is_err());
            assert_eq!(step(&mut owner, I::Cancel), E::Cancel { cascade: template });
            assert_eq!(step(&mut owner, I::Begin { expected: 0 }), E::WasCancelled);
            if template {
                assert_eq!(step(&mut owner, I::Declare), E::Created);
                assert_eq!(owner.state().revision, 6);
            } else {
                assert_eq!(step(&mut owner, I::Subscribe), E::Stale);
            }
        }
    }
}

#[test]
fn deferred_parent_feedback_never_resumes_a_member_paused_independently() {
    let mut child = Owner::new();
    step(&mut child, I::Subscribe);
    assert_eq!(
        step(&mut child, I::ParentPause { held: false }),
        E::Child {
            issue: true,
            retain_pause: true,
            forget: false
        }
    );
    begin(&mut child);
    assert_eq!(
        step(&mut child, I::Pause { via_parent: true }),
        E::Paused {
            cascade: false,
            clear_parent_pause: false
        }
    );
    for held in [false, true] {
        assert_eq!(
            step(&mut child, I::ParentPause { held }),
            E::Child {
                issue: false,
                retain_pause: held,
                forget: false
            }
        );
        assert_eq!(
            step(&mut child, I::ParentResume { held }),
            E::Child {
                issue: held,
                retain_pause: false,
                forget: false
            }
        );
    }
    assert_eq!(child.state().revision, 2);
    assert_eq!(
        step(&mut child, I::ParentCancel),
        E::Child {
            issue: true,
            retain_pause: false,
            forget: true
        }
    );
    assert_eq!(
        step(&mut child, I::MemberGone { before: false }),
        E::Unchanged
    );
    assert_eq!(
        step(&mut child, I::MemberGone { before: true }),
        E::EndMember
    );
    assert_eq!(
        step(&mut child, I::ParentCancel),
        E::Child {
            issue: false,
            retain_pause: false,
            forget: true
        }
    );
}

#[test]
fn a_direct_edit_replaces_the_previous_template_pause() {
    for via_parent in [true, false] {
        let mut child = Owner::new();
        step(&mut child, I::Subscribe);
        begin(&mut child);
        step(&mut child, I::Pause { via_parent: true });
        begin(&mut child);
        assert_eq!(
            step(&mut child, I::Resume { via_parent }),
            E::Renewed {
                cascade: false,
                clear_parent_pause: !via_parent
            }
        );
        let mut child = Owner::recover_from_state(child.state().clone()).unwrap();
        begin(&mut child);
        let E::Paused {
            clear_parent_pause, ..
        } = step(&mut child, I::Pause { via_parent: false })
        else {
            panic!("a direct pause must update the pause owner");
        };
        assert!(clear_parent_pause);
        begin(&mut child);
        assert_eq!(
            step(&mut child, I::Pause { via_parent: false }),
            E::Unchanged
        );
        assert_eq!(
            step(
                &mut child,
                I::ParentResume {
                    held: !clear_parent_pause
                }
            ),
            E::Child {
                issue: false,
                retain_pause: false,
                forget: false
            }
        );
        assert_eq!(child.state().registration_phase, Phase::Paused);
        assert_eq!(child.state().revision, 4);
    }
}

#[test]
fn trimming_mobs_only_ends_a_registration_on_the_last_mob_or_its_host() {
    for (create, template) in [(I::Subscribe, false), (I::Declare, true)] {
        let mut owner = Owner::new();
        step(&mut owner, create);
        assert_eq!(
            step(
                &mut owner,
                I::Prune {
                    affected: true,
                    last: false,
                    home: false
                }
            ),
            E::Trim
        );
        assert_eq!(owner.state().revision, 2);
        assert_eq!(
            step(
                &mut owner,
                I::Prune {
                    affected: true,
                    last: true,
                    home: false
                }
            ),
            if template {
                E::Cancel { cascade: true }
            } else {
                E::EndMember
            }
        );
        assert_eq!(owner.state().revision, 3);
    }
}

#[test]
fn updating_two_child_fields_advances_exactly_one_revision_and_the_right_frontier() {
    for selector in [false, true] {
        for delivery in [false, true] {
            let mut child = Owner::new();
            step(&mut child, I::Subscribe);
            begin(&mut child);
            let action = step(&mut child, I::Maintain { selector, delivery });
            if selector || delivery {
                assert_eq!(
                    action,
                    E::Repoint {
                        reset_frontier: selector
                    }
                );
                assert_eq!(child.state().revision, 2);
            } else {
                assert_eq!(action, E::Unchanged);
                assert_eq!(child.state().revision, 1);
            }
        }
    }
}

#[test]
fn a_recovered_generation_cannot_wrap_or_mix_kinds() {
    let mut source = Owner::new();
    step(&mut source, I::Collect);
    let mut row = source.state().clone();
    row.template = true;
    assert!(Owner::recover_from_state(row).is_err());
    let mut row = source.state().clone();
    row.revision = u64::MAX;
    let mut full = Owner::recover_from_state(row).unwrap();
    begin(&mut full);
    assert!(full.apply(I::Pause { via_parent: false }).is_err());
    assert_eq!(full.state().revision, u64::MAX);
}

#[test]
fn registration_rows_only_install_an_issued_state_and_revision() {
    let sql = include_str!("../../src/mob_announcements/sqlite.rs");
    for line in sql.lines().map(str::trim) {
        if line.contains("state ") {
            for label in ["'active'", "'paused'", "'cancelled'", "'ended'"] {
                assert!(
                    !line.contains(label),
                    "independent registration filter: {line}"
                );
            }
        }
        if [
            "subscription.",
            "source.",
            "found.",
            "template.",
            "existing.",
        ]
        .into_iter()
        .any(|name| line.starts_with(name))
        {
            if line.contains(".state = ") || line.contains(".revision = ") {
                assert!(line.contains("plan."), "new independent writer: {line}");
            }
            assert!(
                !line.contains(".revision +="),
                "new revision writer: {line}"
            );
        }
    }
    for needed in [
        ".maintain_child(",
        ".lost_member(",
        "cascade: registration::Cascade",
        "role_children_of(db, cascade.template())",
        "cascade.child(&child, found.as_ref())",
        "plan.into_cascade()?",
        "if let Some(change) = plan.change()",
        "registration::retirement(&record)?",
        "registration::child_held(",
        "member.linked_to(&child,",
        "stored.pause_link(&plan)",
        "clear_parent_pause(db, &template, &stored, now_ms)?",
        "stored.pause_belongs_to(&child,",
        "QuietChild::Check",
        "registration.install(subscription, role)?",
        ".source_gone(",
        ".require_current(",
        ".prune(",
    ] {
        assert!(sql.contains(needed), "missing production consumer {needed}");
    }
}

#[test]
fn an_edit_grant_requires_the_requested_operation() {
    // A revision check grants an edit. The write and its checkpoint are atomic.
    for effect in &State::schema().effect_dispositions {
        let name = effect.effect_variant.as_str();
        assert_eq!(
            effect.seam_classification
                == meerkat_machine_schema::SeamClassification::OwnerRealizationPlusFeedback,
            matches!(name, "Edit"),
            "{name}",
        );
    }
}

#[test]
fn the_read_side_preserves_the_membership_used_for_recovery() {
    for (phase, observed) in [
        (Phase::Active, E::Current),
        (Phase::Paused, E::Idle),
        (Phase::Cancelled, E::WasCancelled),
        (Phase::Ended, E::HasEnded),
    ] {
        let checkpoint = State {
            registration_phase: phase,
            revision: 1,
            generation: 0,
            template: false,
            source: false,
        };
        let mut owner = Owner::recover_from_state(checkpoint).unwrap();
        assert_eq!(step(&mut owner, I::Observe { expected: 1 }), observed);
        assert_eq!(
            phase.retains_registration(),
            matches!(observed, E::Current | E::Idle)
        );
        assert_eq!(phase.ready(), observed == E::Current);
        assert_eq!(phase.paused(), observed == E::Idle);
        let mut template = owner.state().clone();
        template.template = true;
        assert_eq!(
            phase.allowed_on_template(),
            Owner::recover_from_state(template).is_ok()
        );
        let effect = step(&mut owner, I::MemberGone { before: true });
        assert_eq!(phase.retains_registration(), effect == E::EndMember);
    }
}

#[test]
fn the_same_declaration_cannot_install_again_after_retention() {
    for managed in [true, false] {
        for matching in [true, false] {
            for installed in [true, false] {
                let mut owner = Owner::new();
                let request = || I::ReconcileMissing {
                    managed,
                    matching,
                    installed,
                };
                let preserve = managed && matching && installed;
                assert_eq!(
                    Owner::holds_installation(managed, matching, installed),
                    preserve
                );
                let instruction = if preserve {
                    E::KeepAbsent
                } else {
                    E::ProposePut
                };
                assert_eq!(step(&mut owner, request()), instruction);
                assert_eq!(owner.state().registration_phase, Phase::Vacant);
                assert_eq!(owner.state().revision, 0);
                assert_eq!(step(&mut owner, I::Subscribe), E::Created);
                assert!(owner.apply(request()).is_err());
                assert_eq!(owner.state().revision, 1);
            }
        }
    }
}
