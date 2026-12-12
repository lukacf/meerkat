//! Original remote-turn custody actions and their replay paths.
//! Execution witnesses retain the generated model, guards and invariants.
//! Destroyed custody pairs have conditional proofs, not execution witnesses:
//! the original destroy transition requires custody to be drained.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const INVARIANT: &str = "remote_turn_custody_sets_are_pairwise_disjoint";
const PHASES: &[&str] = &["Running", "Stopped", "Completed"];
const FAMILIES: &[&str] = &[
    "CommitRemoteTurnOutcomePending",
    "CommitRemoteTurnOutcomeReplay",
    "ResolveRemoteTurnObligationCommitted",
    "ResolveRemoteTurnObligationReplay",
    "AcknowledgeRemoteTurnOutcomePresent",
    "AcknowledgeRemoteTurnOutcomeReplay",
    "CommitRemoteTurnOutcomeDisposedReplay",
    "ResolveRemoteTurnObligationDisposedReplay",
];
const RECORDS: &[&str] = &[
    "RecordRemoteTurnObligationFresh",
    "RecordRemoteTurnObligationPendingReplay",
    "RecordRemoteTurnObligationCommittedReplay",
    "RecordRemoteTurnObligationResolvedReplay",
    "RecordRemoteTurnObligationHistoricalReplay",
];
const OBLIGATION: &str = r#"[agent_identity |-> "agentidentity_1", host_id |-> "hostid_1", host_binding_generation |-> 1, member_session_id |-> "sessionid_1", generation |-> 1, fence_token |-> 1, dispatch_sequence |-> 1, input_id |-> "inputid_1", run_id |-> "runid_1", step_id |-> "stepid_1"]"#;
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
        bail!("remote-turn witness needs one DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches(&format!("  {INVARIANT}\n")).count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
    {
        bail!("remote-turn witness profile or invariant anchor changed");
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
            "RemoteTurnCustodyConstraint ==",
            1,
        )
        .replacen("model_step_count <= 8", "model_step_count <= 12", 1);
    let mut branches: Vec<_> = PREFIX
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ Checked_{action}"))
        .collect();
    branches.push(format!(
        "model_step_count = 3 /\\ Checked_RecordRemoteTurnObligationFresh({OBLIGATION})"
    ));
    for phase in PHASES {
        for family in FAMILIES {
            branches.push(format!(
                "model_step_count >= 4 /\\ Checked_{family}{phase}({OBLIGATION})"
            ));
        }
    }
    for action in &RECORDS[1..] {
        branches.push(format!(
            "model_step_count >= 4 /\\ Checked_{action}({OBLIGATION})"
        ));
    }
    // These original quiesce/terminal actions preserve pending, committed and
    // resolved custody; they supply the other two actual lifecycle phases.
    for action in [
        r#"BeginPlacedCompletionLifecycleQuiesceFresh("Complete")"#,
        r#"BeginPlacedCompletionLifecycleQuiesceFreshStop("Stop")"#,
        "StopRunning",
        "CompleteRunning",
    ] {
        branches.push(format!("model_step_count >= 4 /\\ Checked_{action}"));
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
            "  RemoteTurnCustodyConstraint\n",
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
            .with_context(|| format!("remote-turn action {action} missing from catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("remote-turn witness did not generate a checked successor for {action}");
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
        destination.join("exclusivity-remote-turn-custody.cfg"),
        config,
    )?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "mob-remote-turn-custody-witness",
        "exclusivity-remote-turn-custody.cfg",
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
    let dir = match verification_metadir("mob-remote-turn-custody-inputs", VerifyProfile::Ci) {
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
            .context("remote-turn-custody counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "remote-turn custody witness: all 29 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: remote-turn-custody witness cleanup failed: {error:#}\n"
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
    fn mob_remote_turn_custody_profile_preserves_authority_and_requires_successors() {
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
            updated.replace("  RemoteTurnCustodyConstraint\n", "  CiStateConstraint\n"),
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
                    .replace("DeepStateConstraint ==", "RemoteTurnCustodyConstraint ==")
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
        assert_eq!(required_actions().len(), 29);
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
    fn mob_remote_turn_custody_tlc_covers_every_required_action() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let found = run(&source(), &schema(), budget());
        println!("{}", found.output);
        assert!(found.result.is_ok(), "{}\n{:?}", found.output, found.result);
    }
    #[test]
    fn mob_remote_turn_custody_tlc_replays_both_committed_and_resolved() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        for set in ["committed", "resolved"] {
            let dir = tempdir().expect("directory");
            prepare(&source(), dir.path()).expect("prepare");
            let path = dir.path().join("exclusivity.tla");
            let mut text = fs::read_to_string(&path).expect("companion");
            for phase in PHASES {
                let branch = format!(
                    "model_step_count >= 4 /\\ Checked_CommitRemoteTurnOutcomeReplay{phase}({OBLIGATION})"
                );
                assert_eq!(text.matches(&branch).count(), 1);
                text = text.replace(
                    &branch,
                    &format!("({OBLIGATION} \\in {set}_remote_turn_outcomes) /\\ {branch}"),
                );
            }
            fs::write(path, text).expect("isolate replay state");
            let found = capture(dir.path(), budget());
            println!("{set}: {}", found.output);
            let coverage = found.result.expect("TLC passes").expect("coverage");
            ensure_coverage(&wrappers(), &coverage)
                .expect("all actions including restricted replay");
        }
    }
    #[test]
    fn mob_remote_turn_custody_tlc_requires_resolve_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        let path = dir.path().join("exclusivity.tla");
        let text = fs::read_to_string(&path).expect("companion");
        let action = format!("Checked_ResolveRemoteTurnObligationReplayRunning({OBLIGATION})");
        assert_eq!(text.matches(&action).count(), 1);
        fs::write(path, text.replace(&action, "FALSE")).expect("omit replay");
        let found = capture(dir.path(), budget());
        println!("{}", found.output);
        let coverage = found
            .result
            .expect("invariants still pass")
            .expect("coverage");
        let error = ensure_coverage(&wrappers(), &coverage).expect_err("missing action must fail");
        assert!(
            error
                .to_string()
                .contains("ResolveRemoteTurnObligationReplayRunning")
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
    fn mob_remote_turn_custody_tlc_requires_partition_preservation() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        for (action, field) in [
            (
                "CommitRemoteTurnOutcomePendingRunning",
                "pending_remote_turn_outcomes",
            ),
            (
                "ResolveRemoteTurnObligationCommittedRunning",
                "committed_remote_turn_outcomes",
            ),
        ] {
            let dir = tempdir().expect("directory");
            prepare(&source(), dir.path()).expect("prepare");
            mutate_operator(&dir.path().join("model.tla"), action, |body| {
                let update = format!("{field}' = ({field} \\ {{obligation}})");
                assert_eq!(body.matches(&update).count(), 1);
                body.replace(&update, &format!("{field}' = {field}"))
            });
            assert_invariant_failure(capture(dir.path(), budget()), INVARIANT);
        }
    }
    #[test]
    fn mob_remote_turn_custody_tlc_detects_pending_replay_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        for (file, operator) in [
            ("model.tla", "CommitRemoteTurnOutcomeReplayRunning"),
            (
                "exclusivity.tla",
                "GuardEnabled_CommitRemoteTurnOutcomeReplayRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                let guard = r"(IF ((obligation \in committed_remote_turn_outcomes) = TRUE) THEN TRUE ELSE ((obligation \in resolved_remote_turn_outcomes) = TRUE))";
                assert_eq!(body.matches(guard).count(), 1);
                body.replace(
                    guard,
                    &format!(r"({guard} \/ (obligation \in pending_remote_turn_outcomes))"),
                )
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }
}
