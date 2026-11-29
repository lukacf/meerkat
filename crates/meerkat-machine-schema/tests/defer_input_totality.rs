//! Defer-sweep totality pin — the backlog-wedge class killer.
//!
//! The 0.7.23 field failure ("Internal error: DSL rejected
//! DeferInputBehindBacklog: GuardRejected { phase: Attached }" followed by a
//! stranded runtime queue) had one root cause: the runtime loop's
//! whole-failed-batch defer sweep assumed every batch member returned to a
//! work lane, but the machine's own failure realization legitimately resolves
//! members out of the queued world (`ResolveStagedRollbackMaxAttemptsExhausted`
//! abandons an input at the retry cap; boundary-applied members sit in
//! Applied/AppliedPendingConsumption with no lane entry). The shell then
//! treated the machine's own decision as an internal error and dropped the
//! wake, wedging the backlog.
//!
//! The fix is machine-owned totality: `DeferInputBehindBacklog` defers lane
//! members, and `DeferInputBehindBacklogAlreadyResolved` accepts
//! tracked-but-lane-less members that have provably left `Queued` as an
//! explicit no-op. A tracked input claiming `Queued` with no lane entry stays
//! a loud rejection — that is projection corruption, not a resolved member.
//! After exact run cancellation, terminal publication may also archive an
//! input before the defer sweep. The archived no-op requires that exact
//! cancelled terminal run and absence from every live input index.
//!
//! Archived admission was widened once, on purpose, for a refused request:
//! a run whose request was refused with nothing applied ends its inputs
//! with the run (they are not returned to a work lane), and a persistent
//! driver archives them with their receipt before the defer sweep, so the
//! sweep meets inputs the machine no longer tracks. The
//! `DeferInputBehindBacklogEndedWithRefusedRun` no-op accepts such an input
//! only while the machine's own run terminal is that refused request (the
//! run failed, its cause kind is a failed apply, its apply failure cause is
//! `RequestRefused`), for a sweep that is not a cancellation's, and only
//! when the input is absent from every live input index. An untracked input
//! of any other failed batch stays a loud rejection. The arm names no run:
//! a sweep that is not a cancellation's carries none. It is bound to the run
//! terminal the machine holds, which is sound because each sweep directly
//! follows its own run's persisted terminal, before any other run starts.
//!
//! The machine's own staged rollback resolution can also end a member of
//! the failed batch instead of returning it to a lane: at the attempt cap
//! (`ResolveStagedRollbackMaxAttemptsExhausted`) and for a stop of the run
//! the member was staged for (`ResolveStagedRollbackRunStopped`). A
//! persistent driver
//! archives that input with its receipt before the defer sweep. The archive
//! removes every per-input member, so no state the input once had can
//! answer the sweep. The resolution therefore writes a record of its own,
//! `staged_rollback_ended_inputs`, which the archive does not touch, and
//! the `DeferInputBehindBacklogEndedByStagedRollback` no-op accepts an
//! input only when that record names it, for a sweep that is not a
//! cancellation's, and only when the input is absent from every live input
//! index. Absence alone never answers: an untracked input the record does
//! not name stays a loud rejection. The record is one run's
//! (`staged_rollback_ended_run`), and the arm also requires that run to be
//! the run whose terminal the machine holds: the failed run the sweep
//! follows, since a sweep that is not a cancellation's names no run. An
//! input without a run association is never recorded, and the record is
//! cleared when an input is staged again (`StageForRun`), so it does not
//! outlive the sweep it is for. The arm names the cause of a failed apply
//! only to stay apart from the refused-run arm.
//!
//! This test pins all five arms: removing a no-op, absorbing corruption, or
//! widening archived admission must remain a deliberate, reviewed change.
//! A second row pins who writes the record: those two resolutions name an
//! input in it, `StageForRun` clears it, and no other transition touches it.

use meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine;
use meerkat_machine_schema::identity::{EnumTypeId, EnumVariantId, FieldId, IdentityError};
use meerkat_machine_schema::{Expr, Guard, TriggerMatch, Update};

const DEFER_INPUT: &str = "DeferInputBehindBacklog";

const PHASES: [&str; 5] = ["Idle", "Attached", "Running", "Retired", "Stopped"];

fn has_conjunct(expr: &Expr, expected: &Expr) -> bool {
    match expr {
        Expr::And(terms) => terms.iter().any(|term| has_conjunct(term, expected)),
        _ => expr == expected,
    }
}

fn assert_archived_guards(guards: &[Guard]) -> Result<(), IdentityError> {
    let required = [
        Expr::Neq(
            Box::new(Expr::Binding("cancelled_run_id".into())),
            Box::new(Expr::None),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse("turn_terminal_run_id")?)),
            Box::new(Expr::Binding("cancelled_run_id".into())),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse("terminal_outcome")?)),
            Box::new(Expr::Some(Box::new(Expr::NamedVariant {
                enum_name: EnumTypeId::parse("TurnTerminalOutcome")?,
                variant: EnumVariantId::parse("Cancelled")?,
            }))),
        ),
    ];
    for expected in required {
        assert!(
            guards
                .iter()
                .any(|guard| has_conjunct(&guard.expr, &expected)),
            "archived deferral must require {expected:?}, got {guards:?}"
        );
    }
    for index in [
        "input_phases",
        "input_lane",
        "input_recovery_lanes",
        "input_run_associations",
    ] {
        let expected = Expr::Not(Box::new(Expr::MapContainsKey {
            map: Box::new(Expr::Field(FieldId::parse(index)?)),
            key: Box::new(Expr::Binding("input_id".into())),
        }));
        assert!(
            guards
                .iter()
                .any(|guard| has_conjunct(&guard.expr, &expected)),
            "archived deferral must require absence from {index}, got {guards:?}"
        );
    }
    Ok(())
}

fn assert_absent_from_every_live_index(guards: &[Guard]) -> Result<(), IdentityError> {
    for index in [
        "input_phases",
        "input_lane",
        "input_recovery_lanes",
        "input_run_associations",
    ] {
        let expected = Expr::Not(Box::new(Expr::MapContainsKey {
            map: Box::new(Expr::Field(FieldId::parse(index)?)),
            key: Box::new(Expr::Binding("input_id".into())),
        }));
        assert!(
            guards
                .iter()
                .any(|guard| has_conjunct(&guard.expr, &expected)),
            "archived deferral must require absence from {index}, got {guards:?}"
        );
    }
    Ok(())
}

/// The guards of the no-op for an input that ended with a refused run: the
/// sweep is not a cancellation's, the machine's run terminal is a refused
/// request, and the input is absent from every live input index.
fn assert_refused_run_guards(guards: &[Guard]) -> Result<(), IdentityError> {
    let some_variant = |enum_name: &str, variant: &str| -> Result<Expr, IdentityError> {
        Ok(Expr::Some(Box::new(Expr::NamedVariant {
            enum_name: EnumTypeId::parse(enum_name)?,
            variant: EnumVariantId::parse(variant)?,
        })))
    };
    let required = [
        Expr::Eq(
            Box::new(Expr::Binding("cancelled_run_id".into())),
            Box::new(Expr::None),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse("terminal_outcome")?)),
            Box::new(some_variant("TurnTerminalOutcome", "Failed")?),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse("terminal_cause_kind")?)),
            Box::new(some_variant(
                "TurnTerminalCauseKind",
                "RuntimeApplyFailure",
            )?),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse(
                "last_runtime_apply_failure_cause",
            )?)),
            Box::new(some_variant("RuntimeApplyFailureCause", "RequestRefused")?),
        ),
    ];
    for expected in required {
        assert!(
            guards
                .iter()
                .any(|guard| has_conjunct(&guard.expr, &expected)),
            "deferral of an input that ended with a refused run must require {expected:?}, \
             got {guards:?}"
        );
    }
    assert_absent_from_every_live_index(guards)
}

fn disjuncts(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Or(terms) => terms.iter().flat_map(disjuncts).collect(),
        _ => vec![expr],
    }
}

/// The guards of the no-op for an input the staged rollback resolution
/// ended: the sweep is not a cancellation's, the resolution's own record
/// names the input, the run that record is for is the run whose terminal
/// the machine holds, the input is absent from every live input index, and
/// the run terminal is not a refused request (the refused-run arm answers
/// that sweep, so the two never both match).
fn assert_staged_rollback_guards(guards: &[Guard]) -> Result<(), IdentityError> {
    let some_variant = |enum_name: &str, variant: &str| -> Result<Expr, IdentityError> {
        Ok(Expr::Some(Box::new(Expr::NamedVariant {
            enum_name: EnumTypeId::parse(enum_name)?,
            variant: EnumVariantId::parse(variant)?,
        })))
    };
    let required = [
        Expr::Eq(
            Box::new(Expr::Binding("cancelled_run_id".into())),
            Box::new(Expr::None),
        ),
        Expr::Contains {
            collection: Box::new(Expr::Field(FieldId::parse("staged_rollback_ended_inputs")?)),
            value: Box::new(Expr::Binding("input_id".into())),
        },
        Expr::Neq(
            Box::new(Expr::Field(FieldId::parse("staged_rollback_ended_run")?)),
            Box::new(Expr::None),
        ),
        Expr::Eq(
            Box::new(Expr::Field(FieldId::parse("turn_terminal_run_id")?)),
            Box::new(Expr::Field(FieldId::parse("staged_rollback_ended_run")?)),
        ),
    ];
    for expected in required {
        assert!(
            guards
                .iter()
                .any(|guard| has_conjunct(&guard.expr, &expected)),
            "deferral of an input the staged rollback resolution ended must require \
             {expected:?}, got {guards:?}"
        );
    }
    let not_refused = [
        Expr::Neq(
            Box::new(Expr::Field(FieldId::parse("terminal_outcome")?)),
            Box::new(some_variant("TurnTerminalOutcome", "Failed")?),
        ),
        Expr::Neq(
            Box::new(Expr::Field(FieldId::parse("terminal_cause_kind")?)),
            Box::new(some_variant(
                "TurnTerminalCauseKind",
                "RuntimeApplyFailure",
            )?),
        ),
        Expr::Neq(
            Box::new(Expr::Field(FieldId::parse(
                "last_runtime_apply_failure_cause",
            )?)),
            Box::new(some_variant("RuntimeApplyFailureCause", "RequestRefused")?),
        ),
    ];
    assert!(
        guards.iter().any(|guard| {
            let terms = disjuncts(&guard.expr);
            terms.len() == not_refused.len()
                && not_refused.iter().all(|expected| terms.contains(&expected))
        }),
        "deferral of an input the staged rollback resolution ended must require that the run \
         terminal is not a refused request, got {guards:?}"
    );
    assert_absent_from_every_live_index(guards)
}

#[test]
fn defer_input_behind_backlog_is_total_over_resolved_members() -> Result<(), IdentityError> {
    let schema = dsl_meerkat_machine();
    let mut arms: Vec<_> = schema
        .transitions
        .iter()
        .filter(|transition| match &transition.on {
            TriggerMatch::Input { variant, .. } => variant.as_ref() == DEFER_INPUT,
            TriggerMatch::Signal { .. } => false,
        })
        .collect();
    arms.sort_by(|a, b| a.name.as_ref().cmp(b.name.as_ref()));

    // per_phase expands each DSL arm into one named transition per phase.
    let mut expected: Vec<String> = PHASES
        .iter()
        .flat_map(|phase| {
            [
                format!("{DEFER_INPUT}{phase}"),
                format!("{DEFER_INPUT}AlreadyResolved{phase}"),
                format!("{DEFER_INPUT}AlreadyArchived{phase}"),
                format!("{DEFER_INPUT}EndedWithRefusedRun{phase}"),
                format!("{DEFER_INPUT}EndedByStagedRollback{phase}"),
            ]
        })
        .collect();
    expected.sort();
    let names: Vec<&str> = arms.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(
        names, expected,
        "the DeferInputBehindBacklog input must have exactly the defer, \
         already-resolved, exact-cancelled already-archived, \
         ended-with-refused-run and ended-by-staged-rollback arms"
    );

    for arm in arms {
        let name = arm.name.as_ref();
        let guards: Vec<String> = arm
            .guards
            .iter()
            .map(|guard| format!("{:?}", guard.expr))
            .collect();
        assert!(
            guards.iter().any(|g| g.contains("input_lane")),
            "{name}: every arm must be guarded on lane membership or its \
             complement, got {guards:?}"
        );
        if name.contains("AlreadyArchived") {
            assert_archived_guards(&arm.guards)?;
            assert!(
                arm.updates.is_empty() && arm.emit.is_empty(),
                "{name}: archived deferral cannot mutate state or fabricate effects"
            );
        } else if name.contains("EndedWithRefusedRun") {
            assert_refused_run_guards(&arm.guards)?;
            assert!(
                arm.updates.is_empty() && arm.emit.is_empty(),
                "{name}: deferral of an input that ended with a refused run cannot mutate \
                 state or fabricate effects"
            );
        } else if name.contains("EndedByStagedRollback") {
            assert_staged_rollback_guards(&arm.guards)?;
            assert!(
                arm.updates.is_empty() && arm.emit.is_empty(),
                "{name}: deferral of an input the staged rollback resolution ended cannot \
                 mutate state or fabricate effects"
            );
        } else if name.contains("AlreadyResolved") {
            assert!(
                guards.iter().any(|g| g.contains("input_phases")),
                "{name}: the no-op arm must require the input to be tracked, \
                 got {guards:?}"
            );
            assert!(
                guards
                    .iter()
                    .any(|g| g.contains("Queued") && g.contains("input_phases")),
                "{name}: the no-op arm must exclude inputs still claiming \
                 InputPhase::Queued (tracked-but-lane-less Queued is projection \
                 corruption and must stay a loud rejection), got {guards:?}"
            );
            assert!(
                arm.updates.is_empty(),
                "{name}: the already-resolved arm is an explicit no-op: it must \
                 not mutate admission order or lifecycle state"
            );
            assert!(
                arm.emit.is_empty(),
                "{name}: the already-resolved arm must not fabricate effects"
            );
        } else {
            assert!(
                !arm.updates.is_empty(),
                "{name}: the defer arm must reassign the admission sequence"
            );
        }
    }
    Ok(())
}

/// Whether `updates`, at any depth of their conditions, insert a value
/// into the set `field`.
fn inserts_into(updates: &[Update], field: &str) -> bool {
    updates.iter().any(|update| match update {
        Update::SetInsert { field: set, .. } => format!("{set:?}").contains(field),
        Update::Conditional {
            then_updates,
            else_updates,
            ..
        } => inserts_into(then_updates, field) || inserts_into(else_updates, field),
        _ => false,
    })
}

/// The record the staged-rollback no-op reads is written by the machine's
/// own staged rollback resolutions that end an input (the attempt cap, a
/// stop of the input's run): they alone name an input in it, and only an
/// input that has a run association. `StageForRun` clears it and names
/// nothing. No other transition touches it: nothing else can make the
/// sweep pass over an untracked input, and the archive leaves the record
/// alone.
#[test]
fn only_the_ending_staged_rollback_resolutions_write_the_defer_record() {
    const RECORD_INPUTS: &str = "staged_rollback_ended_inputs";
    const RECORD_RUN: &str = "staged_rollback_ended_run";
    let schema = dsl_meerkat_machine();
    let names = |keep: &dyn Fn(&[Update]) -> bool| {
        let mut names: Vec<String> = schema
            .transitions
            .iter()
            .filter(|transition| keep(&transition.updates))
            .map(|transition| transition.name.as_ref().to_string())
            .collect();
        names.sort();
        names
    };
    let family = |arms: &[&str]| {
        let mut expected: Vec<String> = PHASES
            .iter()
            .flat_map(|phase| arms.iter().map(move |arm| format!("{arm}{phase}")))
            .collect();
        expected.sort();
        expected
    };

    assert_eq!(
        names(&|updates| inserts_into(updates, RECORD_INPUTS)),
        family(&[
            "ResolveStagedRollbackMaxAttemptsExhausted",
            "ResolveStagedRollbackRunStopped"
        ]),
        "the transitions that name an input in the staged rollback record"
    );
    assert_eq!(
        names(&|updates| {
            let text = format!("{updates:?}");
            text.contains(RECORD_INPUTS) || text.contains(RECORD_RUN)
        }),
        family(&[
            "ResolveStagedRollbackMaxAttemptsExhausted",
            "ResolveStagedRollbackRunStopped",
            "StageForRun"
        ]),
        "the transitions whose updates touch the staged rollback record"
    );

    for transition in &schema.transitions {
        let name = transition.name.as_ref();
        if name.starts_with("StageForRun") {
            // The clear: the run is set to none and the set to the empty
            // set, unconditionally.
            let clears = |field: &str, value: &Expr| {
                transition.updates.iter().any(|update| {
                    matches!(update, Update::Assign { field: assigned, expr }
                        if format!("{assigned:?}").contains(field) && expr == value)
                })
            };
            assert!(
                clears(RECORD_RUN, &Expr::None) && clears(RECORD_INPUTS, &Expr::EmptySet),
                "{name}: staging an input clears the staged rollback record, got {:?}",
                transition.updates
            );
        } else if inserts_into(&transition.updates, RECORD_INPUTS) {
            // The insert is under the condition that the input has a run
            // association, so an input without one is never recorded.
            let has_run = Expr::MapContainsKey {
                map: Box::new(Expr::Field(
                    FieldId::parse("input_run_associations").expect("a field id"),
                )),
                key: Box::new(Expr::Binding("input_id".into())),
            };
            assert!(
                !transition.updates.iter().any(|update| matches!(
                    update,
                    Update::SetInsert { field, .. } if format!("{field:?}").contains(RECORD_INPUTS)
                )) && transition.updates.iter().any(|update| matches!(
                    update,
                    Update::Conditional { condition, then_updates, .. }
                        if condition == &has_run && inserts_into(then_updates, RECORD_INPUTS)
                )),
                "{name}: the record names an input only under the condition that it has a run \
                 association, got {:?}",
                transition.updates
            );
        }
    }
}
