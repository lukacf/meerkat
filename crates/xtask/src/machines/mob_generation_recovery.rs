//! Replay the two durable generation sources in either order, using the
//! original initialization, recovery action and all generated invariants.
#![allow(clippy::expect_used, clippy::panic)]

use super::*;
use tempfile::tempdir;

const RESULT: &str = "GenerationHighwaterAfterReplay";
const SECOND: &str = "RecoveredSecondRow";

fn prepare(dir: &Path, first: u64, second: u64) {
    let source = repo_root()
        .expect("root")
        .join("specs/machines/mob_machine");
    let model = fs::read_to_string(source.join("model.tla")).expect("model");
    let companion = fs::read_to_string(source.join("exclusivity.tla")).expect("companion");
    let config = fs::read_to_string(source.join("exclusivity-ci.cfg")).expect("config");
    assert_eq!(companion.matches("\nExclusivityNext ==").count(), 1);
    assert!(!companion.contains(SECOND));
    assert!(!companion.contains(RESULT));
    let start = companion.find("\nExclusivityNext ==").expect("next");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("next end");
    let next = format!(
        r#"
{RESULT} ==
    model_step_count < 2 \/ host_binding_generation_highwater["host_a"] = 2

{SECOND} ==
    /\ model_step_count = 1
    /\ Checked_RecoverHostBindingGenerationHighwaterRunning("host_a", {second})

ExclusivityNext ==
    \/ (model_step_count = 0 /\ Checked_RecoverHostBindingGenerationHighwaterRunning("host_a", {first}))
    \/ {SECOND}
    \/ (model_step_count >= 2 /\ Checked_RecoverHostBindingGenerationHighwaterRunning("host_a", 2))
"#
    );
    let mut config = config;
    for (old, new) in [
        (
            "  HostIdValues = {}\n",
            "  HostIdValues = {\"host_a\"}\n".to_string(),
        ),
        (
            "  CiStateConstraint\n",
            "  DeepStateConstraint\n".to_string(),
        ),
        ("INVARIANTS\n", format!("INVARIANTS\n  {RESULT}\n")),
    ] {
        assert_eq!(config.matches(old).count(), 1, "profile anchor {old}");
        config = config.replacen(old, &new, 1);
    }
    fs::write(dir.join("model.tla"), model).expect("copy original model");
    fs::write(
        dir.join("exclusivity.tla"),
        format!("{}{next}{}", &companion[..start], &companion[end..]),
    )
    .expect("scheduled original actions");
    fs::write(dir.join("exclusivity-generation-recovery.cfg"), config).expect("bounded profile");
}

fn capture(dir: &Path) -> TlcCapture {
    run_tlc_capture(
        dir,
        "mob-generation-recovery",
        "exclusivity-generation-recovery.cfg",
        VerifyProfile::Ci,
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        },
        true,
    )
}

fn mutate(dir: &Path, regression: bool) {
    let path = dir.join("model.tla");
    let model = fs::read_to_string(&path).expect("model");
    let start = model
        .find("\nRecoverHostBindingGenerationHighwaterRunning(")
        .expect("recovery operator")
        + 1;
    let end = start + model[start..].find("\n\n").expect("operator end");
    let body = &model[start..end];
    let changed = if regression {
        let lines: Vec<_> = body
            .lines()
            .filter(|line| line.contains("host_binding_generation_highwater' ="))
            .collect();
        let [assignment] = lines.as_slice() else {
            panic!("one highwater assignment")
        };
        assert!(
            assignment.contains("IF "),
            "positive action must preserve a higher floor"
        );
        body.replacen(assignment, "    /\\ host_binding_generation_highwater' = MapSet(host_binding_generation_highwater, host_id, binding_generation)", 1)
    } else {
        // Restore only the old refusal: the second, lower row becomes a
        // dead end, even though it cannot change the correct maximum.
        let first_line = body.find('\n').expect("operator header");
        format!(
            "{}\n    /\\ (IF host_id \\in DOMAIN host_binding_generation_highwater THEN binding_generation >= host_binding_generation_highwater[host_id] ELSE TRUE){}",
            &body[..first_line],
            &body[first_line..]
        )
    };
    fs::write(
        path,
        format!("{}{}{}", &model[..start], changed, &model[end..]),
    )
    .expect("one-action mutant");
}

#[test]
fn mob_generation_recovery_tlc_accepts_both_durable_source_orders() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for (first, second) in [(2, 1), (1, 2)] {
        let dir = tempdir().expect("directory");
        prepare(dir.path(), first, second);
        let checked = capture(dir.path());
        let coverage = checked
            .result
            .expect("recovery order passes TLC")
            .expect("coverage");
        assert!(
            coverage
                .counts_by_operator
                .get(SECOND)
                .is_some_and(|counts| counts.evaluations > 0),
            "second row must generate a checked successor: {}",
            checked.output
        );
    }
}

#[test]
fn mob_generation_recovery_tlc_rejects_refusal_and_regression_mutants() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    for regression in [false, true] {
        let dir = tempdir().expect("directory");
        prepare(dir.path(), 2, 1);
        mutate(dir.path(), regression);
        let checked = capture(dir.path());
        let error = checked.result.expect_err("broken recovery must fail TLC");
        assert!(matches!(
            error.downcast_ref::<TlcRunError>(),
            Some(TlcRunError::Failed { .. })
        ));
        let expected = if regression {
            format!("Invariant {RESULT} is violated")
        } else {
            "Deadlock reached".into()
        };
        assert!(checked.output.contains(&expected), "{}", checked.output);
    }
}
