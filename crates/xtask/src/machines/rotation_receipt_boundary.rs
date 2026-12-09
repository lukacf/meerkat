//! Focused raw-recovery Init/Next controls. These are not persisted-store replays.
//! The original generated actions, frames, and all unrelated invariants remain.
#![allow(clippy::expect_used, clippy::panic, clippy::print_stderr)]
use super::*;
use tempfile::tempdir;
const INVARIANT: &str = "supervisor_rotation_pending_excludes_terminal_receipt";
const GOAL: &str = "RotationBoundaryGoalUnreached";
#[derive(Clone, Copy)]
enum Mode {
    Safety,
    Reach(u64),
    OmitGuard,
    OmitGuardAndInvariant,
}
fn check(
    pending: &str,
    terminal: &str,
    terminal_first: bool,
    same_id: bool,
    submit: bool,
    mode: Mode,
) {
    let mut schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    assert!(schema.invariants.iter().any(|i| i.name == INVARIANT));
    if matches!(mode, Mode::OmitGuard | Mode::OmitGuardAndInvariant) {
        let guard = if terminal_first {
            "pending_operation_not_terminal"
        } else {
            "receipt_does_not_complete_pending_operation"
        };
        let mut changed = 0;
        for transition in &mut schema.transitions {
            let old = transition.guards.len();
            transition.guards.retain(|g| g.name != guard);
            changed += old - transition.guards.len();
        }
        assert_eq!(
            changed, 7,
            "mutant removes only one recovery guard in every declared source phase"
        );
    }
    if matches!(mode, Mode::OmitGuardAndInvariant) {
        schema.invariants.retain(|i| i.name != INVARIANT);
    }
    let artifacts = render_machine_verification_artifacts(&schema)
        .expect("render exact current schema or named mutant");
    let tail = r#""previous", "previous-peer", "previous-address", "previous-key", 0, "next", "next-peer", "next-address", "next-key", 1"#;
    let current = format!(
        r#"Checked_RecoverSupervisorRotationOperationIdle("operation", "{pending}", None, {tail})"#
    );
    let receipt_id = if same_id {
        "operation"
    } else {
        "older-operation"
    };
    let rejection = if terminal == "Rejected" {
        r#"Some("InvalidTarget")"#
    } else {
        "None"
    };
    let receipt = format!(
        r#"Checked_RecoverSupervisorRotationTerminalReceiptIdle("{receipt_id}", "{terminal}", {rejection}, {tail})"#
    );
    let (first, second) = if terminal_first {
        (receipt, current)
    } else {
        (current, receipt)
    };
    let auth = if terminal == "Rejected" {
        "previous"
    } else {
        "next"
    };
    let epoch = u64::from(auth != "previous");
    let probe = if submit {
        format!(
            r#"Checked_SubmitSupervisorRotationExistingPendingIdle("operation", "next", "next-peer", "next-address", "next-key", 1, None, Some("{auth}-peer"), Some("{auth}-key"))"#
        )
    } else {
        format!(
            r#"Checked_ObserveSupervisorRotation{pending}Idle("operation", Some("{auth}-peer"), Some("{auth}-key"), {epoch})"#
        )
    };
    let tape = [
        "Checked_Initialize".into(),
        r#"Checked_RegisterSessionIdle("session", None, {})"#.into(),
        first,
        second,
        probe,
    ];
    let branches = tape
        .iter()
        .enumerate()
        .map(|(step, action)| format!("    \\/ (model_step_count = {step} /\\ {action})"))
        .collect::<Vec<_>>()
        .join("\n");
    let companion = artifacts.exclusivity_model;
    let start = companion.find("\nExclusivityNext ==").expect("next");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("next end");
    let companion = format!(
        "{}\nExclusivityNext ==\n{branches}{}",
        &companion[..start],
        &companion[end..]
    );
    let (body, footer) = companion.trim_end().rsplit_once('\n').expect("footer");
    assert!(footer.bytes().all(|b| b == b'='));
    let goal = match mode {
        Mode::Reach(step) => format!("\n{GOAL} == model_step_count < {step}\n"),
        _ => String::new(),
    };
    let companion = format!(
        "{body}\nRotationBoundaryConstraint == DeepStateConstraint /\\ model_step_count <= 6\n{goal}{footer}\n"
    );
    let mut cfg = artifacts.exclusivity_ci_cfg;
    for (old, new) in [
        (
            "  StringValues = {}\n",
            "  StringValues = {\"operation\", \"older-operation\", \"previous\", \"previous-peer\", \"previous-address\", \"previous-key\", \"next\", \"next-peer\", \"next-address\", \"next-key\"}\n",
        ),
        (
            "  SessionIdValues = {}\n",
            "  SessionIdValues = {\"session\"}\n",
        ),
        ("  RunIdValues = {}\n", "  RunIdValues = {\"run\"}\n"),
        ("  CiStateConstraint\n", "  RotationBoundaryConstraint\n"),
    ] {
        assert_eq!(cfg.matches(old).count(), 1);
        cfg = cfg.replacen(old, new, 1);
    }
    if matches!(mode, Mode::Reach(_)) {
        cfg = cfg.replacen("CONSTRAINTS\n", &format!("  {GOAL}\nCONSTRAINTS\n"), 1);
    }
    cfg.push_str("CHECK_DEADLOCK FALSE\n");
    let dir = tempdir().expect("fresh inputs");
    fs::write(dir.path().join("model.tla"), artifacts.model).expect("model");
    fs::write(dir.path().join("exclusivity.tla"), companion).expect("companion");
    fs::write(dir.path().join("exclusivity-rotation-boundary.cfg"), cfg).expect("config");
    let capture = run_tlc_capture(
        dir.path(),
        "rotation-receipt-boundary",
        "exclusivity-rotation-boundary.cfg",
        VerifyProfile::Ci,
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        },
        false,
    );
    eprintln!(
        "rotation boundary: pending={pending}, terminal={terminal}, terminal_first={terminal_first}, same_id={same_id}, submit={submit}\n{}",
        capture.output
    );
    let expected = match mode {
        Mode::Safety => None,
        Mode::Reach(_) => Some(GOAL),
        Mode::OmitGuard => Some(INVARIANT),
        Mode::OmitGuardAndInvariant => Some("NoAmbiguousTransition"),
    };
    if let Some(expected) = expected {
        let error = capture
            .result
            .expect_err("negative/goal control must produce actual counterexample");
        assert!(
            matches!(
                error.downcast_ref::<TlcRunError>(),
                Some(TlcRunError::Failed { .. })
            ),
            "{error:#}"
        );
        assert!(
            capture
                .output
                .contains(&format!("Invariant {expected} is violated")),
            "unexpected TLC failure"
        );
    } else {
        capture
            .result
            .expect("all declared invariants and exclusivity must pass");
        assert!(
            capture
                .output
                .contains("Model checking completed. No error has been found.")
        );
    }
}
fn positives(pending: &str, terminal: &str) {
    if env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for terminal_first in [false, true] {
        for submit in [false, true] {
            for mode in [Mode::Safety, Mode::Reach(5)] {
                check(pending, terminal, terminal_first, false, submit, mode);
            }
        }
    }
}
fn refusals(pending: &str, terminal: &str) {
    if env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for terminal_first in [false, true] {
        for mode in [
            Mode::Safety,
            Mode::Reach(3),
            Mode::OmitGuard,
            Mode::OmitGuardAndInvariant,
        ] {
            check(pending, terminal, terminal_first, true, false, mode);
        }
    }
}
macro_rules! rows {
    ($positive:ident,$negative:ident,$pending:literal,$terminal:literal) => {
        #[test]
        fn $positive() {
            positives($pending, $terminal);
        }
        #[test]
        fn $negative() {
            refusals($pending, $terminal);
        }
    };
}
rows!(
    meerkat_rotation_witness_tlc_controls_previous_completed_positive,
    meerkat_rotation_witness_tlc_controls_previous_completed_recovery_refusal,
    "PreviousRevokePending",
    "Completed"
);
rows!(
    meerkat_rotation_witness_tlc_controls_previous_rejected_positive,
    meerkat_rotation_witness_tlc_controls_previous_rejected_recovery_refusal,
    "PreviousRevokePending",
    "Rejected"
);
rows!(
    meerkat_rotation_witness_tlc_controls_next_completed_positive,
    meerkat_rotation_witness_tlc_controls_next_completed_recovery_refusal,
    "NextPublishPending",
    "Completed"
);
rows!(
    meerkat_rotation_witness_tlc_controls_next_rejected_positive,
    meerkat_rotation_witness_tlc_controls_next_rejected_recovery_refusal,
    "NextPublishPending",
    "Rejected"
);

/// Separate from the pending-current controls above: both records are terminal,
/// have different IDs and descriptors, and must survive both recovery orders.
fn terminal_current_with_other_history(
    current: &str,
    older: &str,
    history_first: bool,
    reach: bool,
) {
    const PRESERVED: &str = "TerminalRotationReceiptsPreserved";
    const REACHED: &str = "TerminalRotationPairUnreached";
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let artifacts = render_machine_verification_artifacts(&schema).expect("current schema");
    let rejection = |phase| {
        if phase == "Rejected" {
            r#"Some("InvalidTarget")"#
        } else {
            "None"
        }
    };
    let tail = |id, epoch| {
        format!(
            r#""{id}-previous", "{id}-previous-peer", "{id}-previous-address", "{id}-previous-key", {epoch}, "{id}-next", "{id}-next-peer", "{id}-next-address", "{id}-next-key", {}"#,
            epoch + 1
        )
    };
    let current_recovery = format!(
        r#"Checked_RecoverSupervisorRotationOperationIdle("current", "{current}", {}, {})"#,
        rejection(current),
        tail("current", 2)
    );
    let older_recovery = format!(
        r#"Checked_RecoverSupervisorRotationTerminalReceiptIdle("older", "{older}", {}, {})"#,
        rejection(older),
        tail("older", 0)
    );
    let (first, second) = if history_first {
        (older_recovery, current_recovery)
    } else {
        (current_recovery, older_recovery)
    };
    let mut tape = vec![
        "Checked_Initialize".into(),
        r#"Checked_RegisterSessionIdle("session", None, {})"#.into(),
        first,
        second,
    ];
    for (id, phase, previous_epoch) in [("current", current, 2), ("older", older, 0)] {
        let participant = if phase == "Rejected" {
            "previous"
        } else {
            "next"
        };
        let epoch = previous_epoch + u64::from(phase != "Rejected");
        tape.push(format!(
            r#"Checked_ObserveSupervisorRotation{phase}Idle("{id}", Some("{id}-{participant}-peer"), Some("{id}-{participant}-key"), {epoch})"#
        ));
        tape.push(format!(
            r#"Checked_SubmitSupervisorRotationExisting{phase}Idle("{id}", "{id}-next", "{id}-next-peer", "{id}-next-address", "{id}-next-key", {}, None, Some("{id}-{participant}-peer"), Some("{id}-{participant}-key"))"#,
            previous_epoch + 1
        ));
    }
    let branches = tape
        .iter()
        .enumerate()
        .map(|(step, action)| format!("    \\/ (model_step_count = {step} /\\ {action})"))
        .collect::<Vec<_>>()
        .join("\n");
    let companion = artifacts.exclusivity_model;
    let start = companion.find("\nExclusivityNext ==").expect("next");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("next end");
    let companion = format!(
        "{}\nExclusivityNext ==\n{branches}{}",
        &companion[..start],
        &companion[end..]
    );
    let (body, footer) = companion.trim_end().rsplit_once('\n').expect("footer");
    assert!(footer.bytes().all(|b| b == b'='));
    // The witness is a reached state with two complete, distinguishable
    // receipts, not merely an execution counter. The safety invariant keeps
    // that exact state after every authorized observation and replay.
    let mut facts = vec![
        r#"supervisor_rotation_operation_id = Some("current")"#.to_owned(),
        format!(r#"supervisor_rotation_phase = Some("{current}")"#),
        r#"DOMAIN supervisor_rotation_terminal_phases = {"current", "older"}"#.to_owned(),
    ];
    facts.push(format!(
        "supervisor_rotation_rejection = {}",
        rejection(current)
    ));
    for (side, epoch) in [("previous", 2), ("next", 3)] {
        for (field, suffix) in [
            ("name", ""),
            ("peer_id", "-peer"),
            ("address", "-address"),
            ("signing_public_key", "-key"),
        ] {
            facts.push(format!(
                r#"supervisor_rotation_{side}_{field} = Some("current-{side}{suffix}")"#
            ));
        }
        facts.push(format!("supervisor_rotation_{side}_epoch = Some({epoch})"));
    }
    let mut strings = vec!["current".to_owned(), "older".to_owned()];
    for (id, phase, previous_epoch) in [("current", current, 2), ("older", older, 0)] {
        facts.push(format!(
            r#"supervisor_rotation_terminal_phases["{id}"] = "{phase}""#
        ));
        facts.push(if phase == "Rejected" {
            format!(r#"supervisor_rotation_terminal_rejections["{id}"] = "InvalidTarget""#)
        } else {
            format!(r#""{id}" \notin DOMAIN supervisor_rotation_terminal_rejections"#)
        });
        for (side, epoch) in [("previous", previous_epoch), ("next", previous_epoch + 1)] {
            for (field, suffix) in [
                ("names", ""),
                ("peer_ids", "-peer"),
                ("addresses", "-address"),
                ("signing_public_keys", "-key"),
            ] {
                let value = format!("{id}-{side}{suffix}");
                facts.push(format!(
                    r#"supervisor_rotation_terminal_{side}_{field}["{id}"] = "{value}""#
                ));
                strings.push(value);
            }
            facts.push(format!(
                r#"supervisor_rotation_terminal_{side}_epochs["{id}"] = {epoch}"#
            ));
        }
    }
    let facts = facts.join("\n    /\\ ");
    let companion = format!(
        "{body}\nTerminalRotationPair ==\n    /\\ {facts}\n{PRESERVED} == model_step_count < 4 \\/ TerminalRotationPair\n{REACHED} == ~(model_step_count = 8 /\\ TerminalRotationPair)\n{footer}\n"
    );
    let string_values = strings
        .iter()
        .map(|value| format!("\"{value}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut cfg = artifacts.exclusivity_ci_cfg;
    for (old, new) in [
        (
            "  StringValues = {}\n",
            format!("  StringValues = {{{string_values}}}\n"),
        ),
        (
            "  SessionIdValues = {}\n",
            "  SessionIdValues = {\"session\"}\n".into(),
        ),
        ("  RunIdValues = {}\n", "  RunIdValues = {\"run\"}\n".into()),
        ("  CiStateConstraint\n", "  DeepStateConstraint\n".into()),
    ] {
        assert_eq!(cfg.matches(old).count(), 1);
        cfg = cfg.replacen(old, &new, 1);
    }
    let extra_invariants = if reach {
        format!("  {PRESERVED}\n  {REACHED}\n")
    } else {
        format!("  {PRESERVED}\n")
    };
    cfg = cfg.replacen(
        "CONSTRAINTS\n",
        &format!("{extra_invariants}CONSTRAINTS\n"),
        1,
    );
    cfg.push_str("CHECK_DEADLOCK FALSE\n");
    let dir = tempdir().expect("fresh terminal pair inputs");
    fs::write(dir.path().join("model.tla"), artifacts.model).expect("model");
    fs::write(dir.path().join("exclusivity.tla"), companion).expect("companion");
    fs::write(dir.path().join("exclusivity-terminal-rotation.cfg"), cfg).expect("config");
    let capture = run_tlc_capture(
        dir.path(),
        "terminal-rotation-pair",
        "exclusivity-terminal-rotation.cfg",
        VerifyProfile::Ci,
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        },
        false,
    );
    eprintln!(
        "terminal rotation pair: current={current}, older={older}, history_first={history_first}, reach={reach}\n{}",
        capture.output
    );
    if reach {
        let error = capture
            .result
            .expect_err("two distinct terminal receipts must be reachable after both probes");
        assert!(
            matches!(
                error.downcast_ref::<TlcRunError>(),
                Some(TlcRunError::Failed { .. })
            ),
            "{error:#}"
        );
        assert!(
            capture
                .output
                .contains(&format!("Invariant {REACHED} is violated")),
            "unexpected TLC failure"
        );
    } else {
        capture
            .result
            .expect("all original invariants, exclusivity and receipt preservation");
        assert!(
            capture
                .output
                .contains("Model checking completed. No error has been found.")
        );
    }
}

#[test]
fn meerkat_rotation_witness_tlc_controls_terminal_current_distinct_history() {
    if env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for current in ["Completed", "Rejected"] {
        for older in ["Completed", "Rejected"] {
            for history_first in [false, true] {
                for reach in [false, true] {
                    terminal_current_with_other_history(current, older, history_first, reach);
                }
            }
        }
    }
}
