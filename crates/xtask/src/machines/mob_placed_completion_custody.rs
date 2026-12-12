//! Original placed-completion custody actions and their replay paths.
//! Execution witnesses retain the generated model, guards and invariants.
//! Stopped and Completed live custody is reached through original recovery
//! signals after an ordinary, drained lifecycle transition.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const INVARIANT: &str = "placed_completion_custody_is_well_partitioned";
const PHASES: &[&str] = &["Running", "Stopped", "Completed"];
const FAMILIES: &[&str] = &[
    "RecordPlacedCompletionObligationPendingReplay",
    "RecordPlacedCompletionObligationResolvedReplay",
    "RecordPlacedCompletionObligationHistoricalReplay",
    "RequestPlacedCompletionCancellationPending",
    "RequestPlacedCompletionCancellationReplay",
    "RequestPlacedCompletionCancellationTerminalReplay",
    "ResolvePlacedCompletionOutcomePending",
    "ResolvePlacedCompletionOutcomeReplay",
    "ResolvePlacedCompletionOutcomeHistoricalReplay",
    "ClosePlacedCompletionOutcomePending",
    "ClosePlacedCompletionOutcomeReplay",
    "AcknowledgePlacedCompletionOutcomePresent",
    "AcknowledgePlacedCompletionOutcomeReplay",
    "DisposePlacedCompletionOutcome",
];
const RECORDS: &[&str] = &["RecordPlacedCompletionObligationFresh"];
const OBLIGATION: &str = r#"[agent_identity |-> "agentidentity_1", host_id |-> "hostid_1", host_binding_generation |-> 1, member_session_id |-> "sessionid_1", generation |-> 1, fence_token |-> 1, dispatch_sequence |-> 1, input_id |-> "inputid_1"]"#;
const PREFIX: &[&str] = &[
    r#"RecoverOwnerBridgeSessionRunning("sessionid_2", FALSE, FALSE)"#,
    r#"RecoverHostBindingRunning("hostid_1", "peersigningkey_2", "peeraddress_2", 1, 1, 4, 4, "alpha", TRUE, FALSE, TRUE, TRUE, FALSE, FALSE, {}, FALSE, None, FALSE)"#,
    r#"RecoverCommittedPlacedSpawnRunning("placedspawnid_1", "agentidentity_1", "agentruntimeid_1", 1, 1, "hostid_1", 1, "sessionid_1", [name |-> "peername_1", peer_id |-> "peerid_1", address |-> "peeraddress_1", signing_key |-> "peersigningkey_1", transport |-> "Inproc"], "alpha", "TurnDriven", FALSE, "alpha", "sessionid_2", FALSE)"#,
];

fn required_actions() -> Vec<String> {
    RECORDS
        .iter()
        .map(|name| (*name).to_owned())
        .chain(PHASES.iter().flat_map(|phase| {
            FAMILIES
                .iter()
                .map(move |family| format!("{family}{phase}"))
        }))
        .collect()
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("placed-completion witness needs one DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches(&format!("  {INVARIANT}\n")).count() != 1
        || config
            .matches("  placed_completion_sequences_are_bounded\n")
            .count()
            != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
    {
        bail!("placed-completion witness profile or invariant anchor changed");
    }
    let start = companion
        .find("\nExclusivityNext ==")
        .context("next anchor")?;
    let end = start
        + 1
        + companion[start + 1..]
            .find("\n\n")
            .context("next boundary")?;
    let constraint = constraint
        .replacen(
            "DeepStateConstraint ==",
            "PlacedCompletionCustodyConstraint ==",
            1,
        )
        .replacen("model_step_count <= 8", "model_step_count <= 12", 1);
    let mut branches: Vec<_> = PREFIX
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ Checked_{action}"))
        .collect();
    branches.push(format!(
        "model_step_count = 3 /\\ Checked_RecordPlacedCompletionObligationFresh({OBLIGATION})"
    ));
    for phase in PHASES {
        for family in FAMILIES {
            branches.push(format!(
                "model_step_count >= 4 /\\ Checked_{family}{phase}({OBLIGATION})"
            ));
        }
    }
    // Original lifecycle transitions drain completion custody. Recover it
    // afterwards using the original signals, never an injected initializer.
    for phase in PHASES {
        for action in [
            format!("RecoverPendingPlacedCompletion{phase}({OBLIGATION}, FALSE)"),
            format!("RecoverPendingPlacedCompletion{phase}({OBLIGATION}, TRUE)"),
            format!("RecoverResolvedPlacedCompletion{phase}({OBLIGATION})"),
        ] {
            branches.push(format!("model_step_count >= 4 /\\ Checked_{action}"));
        }
    }
    for action in [
        r#"BeginPlacedCompletionLifecycleQuiesceFresh("Complete")"#,
        r#"BeginPlacedCompletionLifecycleQuiesceFreshStop("Stop")"#,
        "StopRunning",
        "CompleteRunning",
    ] {
        branches.push(format!("model_step_count >= 3 /\\ Checked_{action}"));
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!("\n{constraint}\n\nExclusivityNext ==\n"));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config.replacen(
            "  CiStateConstraint\n",
            "  PlacedCompletionCustodyConstraint\n",
            1,
        ),
    ))
}

fn ensure_coverage(
    wrappers: &std::collections::BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    for action in required_actions() {
        let wrapper = wrappers
            .get(&action)
            .with_context(|| format!("placed-completion action {action} missing from catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("placed-completion witness did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

fn prepare(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    let model = fs::read_to_string(source.join("model.tla"))?;
    let companion = fs::read_to_string(source.join("exclusivity.tla"))?;
    let config = fs::read_to_string(source.join("exclusivity-ci.cfg"))?;
    let (companion, config) = profile(&model, &companion, &config)?;
    fs::write(destination.join("model.tla"), model)?;
    fs::write(destination.join("exclusivity.tla"), companion)?;
    fs::write(
        destination.join("exclusivity-placed-completion-custody.cfg"),
        config,
    )?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "mob-placed-completion-custody-witness",
        "exclusivity-placed-completion-custody.cfg",
        VerifyProfile::Ci,
        TlcRunBudget {
            cap: budget.cap.min(Duration::from_mins(3)),
            ..budget
        },
        true,
    )
}

pub(super) fn run(
    source: &Path,
    schema: &impl super::ExclusivityProjection,
    budget: TlcRunBudget,
) -> TlcCapture {
    let dir = match verification_metadir("mob-placed-completion-custody-inputs", VerifyProfile::Ci)
    {
        Ok(dir) => dir,
        Err(error) => {
            return TlcCapture {
                output: String::new(),
                result: Err(error),
            };
        }
    };
    let mut output = String::new();
    let result = (|| {
        prepare(source, &dir)?;
        let checked = capture(&dir, budget);
        output = checked.output;
        let coverage = checked
            .result?
            .context("placed-completion-custody counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "placed-completion custody witness: all 43 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: placed-completion-custody witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic)]
    use super::*;
    use meerkat_machine_schema::MachineSchema;
    use tempfile::tempdir;
    fn source() -> std::path::PathBuf {
        super::super::repo_root()
            .expect("root")
            .join("specs/machines/mob_machine")
    }
    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_mob_machine()
    }
    fn budget() -> TlcRunBudget {
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        }
    }
    fn wrappers() -> std::collections::BTreeMap<String, String> {
        machine_exclusivity_transition_names(&schema()).expect("wrappers")
    }
    #[test]
    fn mob_placed_completion_custody_profile_preserves_authority_and_requires_successors() {
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        assert_eq!(
            fs::read(source().join("model.tla")).expect("model"),
            fs::read(dir.path().join("model.tla")).expect("copy")
        );
        let model = fs::read_to_string(source().join("model.tla")).expect("model");
        let companion = fs::read_to_string(source().join("exclusivity.tla")).expect("companion");
        let config = fs::read_to_string(source().join("exclusivity-ci.cfg")).expect("config");
        let (witness, updated) = profile(&model, &companion, &config).expect("profile");
        assert_eq!(
            updated.replace(
                "  PlacedCompletionCustodyConstraint\n",
                "  CiStateConstraint\n"
            ),
            config
        );
        let start = companion.find("\nExclusivityNext ==").expect("next");
        let end = start + 1 + companion[start + 1..].find("\n\n").expect("boundary");
        assert!(witness.starts_with(&companion[..start]));
        assert!(witness.ends_with(&companion[end..]));
        let deep = model
            .lines()
            .find(|line| line.starts_with("DeepStateConstraint =="))
            .expect("deep");
        assert!(
            witness.contains(
                &deep
                    .replace(
                        "DeepStateConstraint ==",
                        "PlacedCompletionCustodyConstraint =="
                    )
                    .replace("model_step_count <= 8", "model_step_count <= 12")
            )
        );
        assert!(
            profile(
                &model,
                &companion,
                &config.replace(&format!("  {INVARIANT}\n"), "")
            )
            .is_err()
        );
        assert!(
            profile(
                &model,
                &companion,
                &config.replace("  placed_completion_sequences_are_bounded\n", "")
            )
            .is_err()
        );
        assert!(profile(&model, &companion, &format!("{config}{config}")).is_err());
        assert!(profile(&model, &format!("{companion}{companion}"), &config).is_err());
        assert!(
            profile(
                &model.replace("DeepStateConstraint ==", "OldConstraint =="),
                &companion,
                &config
            )
            .is_err()
        );
        let wrappers = wrappers();
        let mut coverage = TlcCoverageSummary::default();
        assert_eq!(required_actions().len(), 43);
        for action in required_actions() {
            coverage.counts_by_operator.insert(
                wrappers[&action].clone(),
                super::super::TlcCoverageCounts {
                    truth_hits: 0,
                    evaluations: 1,
                },
            );
        }
        ensure_coverage(&wrappers, &coverage).expect("complete");
        for action in required_actions() {
            let mut missing = coverage.clone();
            missing.counts_by_operator.remove(&wrappers[&action]);
            assert!(ensure_coverage(&wrappers, &missing).is_err(), "{action}");
            missing.counts_by_operator.insert(
                wrappers[&action].clone(),
                super::super::TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: 0,
                },
            );
            assert!(
                ensure_coverage(&wrappers, &missing).is_err(),
                "guard only {action}"
            );
        }
    }
    #[test]
    fn mob_placed_completion_custody_tlc_covers_every_required_action() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let found = run(&source(), &schema(), budget());
        println!("{}", found.output);
        assert!(found.result.is_ok(), "{}\n{:?}", found.output, found.result);
    }
    #[test]
    fn mob_placed_completion_custody_tlc_requires_cancel_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        let path = dir.path().join("exclusivity.tla");
        let text = fs::read_to_string(&path).expect("companion");
        let action =
            format!("Checked_RequestPlacedCompletionCancellationReplayRunning({OBLIGATION})");
        assert_eq!(text.matches(&action).count(), 1);
        fs::write(path, text.replace(&action, "FALSE")).expect("omit replay");
        let found = capture(dir.path(), budget());
        println!("{}", found.output);
        let coverage = found
            .result
            .expect("invariants still pass")
            .expect("coverage");
        let error = ensure_coverage(&wrappers(), &coverage).expect_err("missing replay must fail");
        assert!(
            error
                .to_string()
                .contains("RequestPlacedCompletionCancellationReplayRunning")
        );
    }
    #[test]
    fn mob_placed_completion_custody_tlc_requires_terminal_recovery() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        let path = dir.path().join("exclusivity.tla");
        let mut text = fs::read_to_string(&path).expect("companion");
        for action in [
            format!("Checked_RecoverPendingPlacedCompletionStopped({OBLIGATION}, FALSE)"),
            format!("Checked_RecoverPendingPlacedCompletionStopped({OBLIGATION}, TRUE)"),
            format!("Checked_RecoverResolvedPlacedCompletionStopped({OBLIGATION})"),
        ] {
            assert_eq!(text.matches(&action).count(), 1);
            text = text.replace(&action, "FALSE");
        }
        fs::write(path, text).expect("omit recovery");
        let found = capture(dir.path(), budget());
        let coverage = found
            .result
            .expect("invariants still pass")
            .expect("coverage");
        let error = ensure_coverage(&wrappers(), &coverage).expect_err("missing custody must fail");
        assert!(
            error
                .to_string()
                .contains("RecordPlacedCompletionObligationPendingReplayStopped")
        );
    }
    fn mutate_operator(path: &Path, operator: &str, mutate: impl FnOnce(&str) -> String) {
        let original = fs::read_to_string(path).expect("generated source");
        let anchor = format!("\n{operator}(");
        assert_eq!(original.matches(&anchor).count(), 1);
        let start = original.find(&anchor).expect("operator") + 1;
        let end = start + original[start..].find("\n\n").expect("operator boundary");
        let body = mutate(&original[start..end]);
        assert_ne!(body, original[start..end]);
        fs::write(
            path,
            format!("{}{body}{}", &original[..start], &original[end..]),
        )
        .expect("write mutant");
    }

    fn assert_invariant_failure(found: TlcCapture, invariant: &str) {
        assert!(found.result.is_err(), "{}", found.output);
        assert!(
            found
                .output
                .contains(&format!("Invariant {invariant} is violated.")),
            "{}",
            found.output
        );
    }
    #[test]
    fn mob_placed_completion_custody_tlc_requires_partition_preservation() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        for field in [
            "pending_placed_completion_outcomes",
            "cancel_requested_placed_completion_outcomes",
        ] {
            let dir = tempdir().expect("directory");
            prepare(&source(), dir.path()).expect("prepare");
            mutate_operator(
                &dir.path().join("model.tla"),
                "ResolvePlacedCompletionOutcomePendingRunning",
                |body| {
                    let update = format!("{field}' = ({field} \\ {{obligation}})");
                    assert_eq!(body.matches(&update).count(), 1);
                    body.replace(&update, &format!("{field}' = {field}"))
                },
            );
            assert_invariant_failure(capture(dir.path(), budget()), INVARIANT);
        }
    }
    #[test]
    fn mob_placed_completion_custody_tlc_requires_sequence_preservation() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        mutate_operator(
            &dir.path().join("model.tla"),
            "RecordPlacedCompletionObligationFresh",
            |body| {
                let update = "placed_completion_dispatch_sequence' = obligation.dispatch_sequence";
                assert_eq!(body.matches(update).count(), 1);
                body.replace(
                    update,
                    "placed_completion_dispatch_sequence' = placed_completion_dispatch_sequence",
                )
            },
        );
        assert_invariant_failure(
            capture(dir.path(), budget()),
            "placed_completion_sequences_are_bounded",
        );
    }
    #[test]
    fn mob_placed_completion_custody_tlc_detects_pending_replay_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        for (file, operator) in [
            ("model.tla", "ResolvePlacedCompletionOutcomeReplayRunning"),
            (
                "exclusivity.tla",
                "GuardEnabled_ResolvePlacedCompletionOutcomeReplayRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                let guard = r"((obligation \in resolved_placed_completion_outcomes) = TRUE)";
                assert_eq!(body.matches(guard).count(), 1);
                body.replace(
                    guard,
                    &format!(r"({guard} \/ (obligation \in pending_placed_completion_outcomes))"),
                )
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }
}
