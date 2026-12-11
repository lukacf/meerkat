//! Original placed-kickoff custody actions and their replay paths.
//! Execution witnesses retain the generated model, guards and invariants.
//! The original placed-member, kickoff and lifecycle actions establish every
//! witnessed state; no recovered initializer or runtime guard is substituted.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const INVARIANT: &str = "placed_kickoff_custody_sets_are_disjoint";
const PHASE_INVARIANT: &str = "kickoff_starting_excludes_pending_and_cancelled";
const PHASES: &[&str] = &["Running", "Stopped", "Completed"];
const FAMILIES: &[&str] = &[
    "StartPlacedKickoffPendingReplay",
    "StartPlacedKickoffResolvedReplay",
    "StartPlacedKickoffFinalReplay",
    "ResolvePlacedKickoffStartedFresh",
    "ResolvePlacedKickoffStartedAfterCancellation",
    "ResolvePlacedKickoffStartedReplay",
    "ResolvePlacedKickoffStartedFinalReplay",
    "ResolvePlacedKickoffCallbackPendingFresh",
    "ResolvePlacedKickoffCallbackPendingAfterCancellation",
    "ResolvePlacedKickoffCallbackPendingReplay",
    "ResolvePlacedKickoffCallbackPendingFinalReplay",
    "ResolvePlacedKickoffFailedFresh",
    "ResolvePlacedKickoffFailedAfterCancellation",
    "ResolvePlacedKickoffFailedReplay",
    "ResolvePlacedKickoffFailedFinalReplay",
    "ResolvePlacedKickoffCancelledFresh",
    "ResolvePlacedKickoffCancelledReplay",
    "ResolvePlacedKickoffCancelledFinalReplay",
    "RejectPlacedKickoffBeforeAdmissionFresh",
    "RejectPlacedKickoffBeforeAdmissionAfterCancellation",
    "RejectPlacedKickoffBeforeAdmissionReplay",
    "AcknowledgePlacedKickoffOutcomePresent",
    "AcknowledgePlacedKickoffOutcomeReplay",
    "DisposePlacedKickoffObligationActive",
    "DisposePlacedKickoffObligationTerminal",
    "DisposePlacedKickoffObligationReplay",
];
const RECORDS: &[&str] = &[
    "StartPlacedKickoffFresh",
    "KickoffMarkPending",
    "KickoffMarkStarting",
    "KickoffMarkStartingReplayRunning",
];
const OBLIGATION: &str = r#"[agent_identity |-> "agentidentity_1", host_id |-> "hostid_1", host_binding_generation |-> 1, member_session_id |-> "sessionid_1", generation |-> 1, fence_token |-> 1, input_id |-> "inputid_1", objective_id |-> "alpha"]"#;
const PREFIX: &[&str] = &[
    r#"RecoverOwnerBridgeSessionRunning("sessionid_2", FALSE, FALSE)"#,
    r#"RecoverHostBindingRunning("hostid_1", "peersigningkey_2", "peeraddress_2", 1, 1, 4, 4, "alpha", TRUE, TRUE, TRUE, TRUE, FALSE, FALSE, {}, FALSE, None, FALSE)"#,
    r#"RecoverCommittedPlacedSpawnRunning("placedspawnid_1", "agentidentity_1", "agentruntimeid_1", 1, 1, "hostid_1", 1, "sessionid_1", [name |-> "peername_1", peer_id |-> "peerid_1", address |-> "peeraddress_1", signing_key |-> "peersigningkey_1", transport |-> "Inproc"], "alpha", "AutonomousHost", FALSE, "alpha", "sessionid_2", FALSE)"#,
    r#"KickoffMarkPending("agentidentity_1", "alpha")"#,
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
        .chain(PHASES.iter().flat_map(|phase| {
            [
                format!("KickoffCancelRequested{phase}"),
                format!("KickoffCancelRequestedLateArrival{phase}"),
            ]
        }))
        .collect()
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("placed-kickoff witness needs one DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches(&format!("  {INVARIANT}\n")).count() != 1
        || config.matches(&format!("  {PHASE_INVARIANT}\n")).count() != 1
        || config
            .matches("  retained_placed_kickoff_correlations_are_injective_and_live\n")
            .count()
            != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
    {
        bail!("placed-kickoff witness profile or invariant anchor changed");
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
            "PlacedKickoffCustodyConstraint ==",
            1,
        )
        .replacen("model_step_count <= 8", "model_step_count <= 12", 1);
    let mut branches: Vec<_> = PREFIX
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ Checked_{action}"))
        .collect();
    branches.push(format!(
        r"model_step_count = 4 /\ Checked_StartPlacedKickoffFresh({OBLIGATION})"
    ));
    branches
        .push(r#"model_step_count = 4 /\ Checked_KickoffMarkStarting("agentidentity_1")"#.into());
    branches.push(
        r#"model_step_count >= 5 /\ Checked_KickoffMarkStartingReplayRunning("agentidentity_1")"#
            .into(),
    );
    for phase in PHASES {
        for family in FAMILIES {
            let error = if family.starts_with("ResolvePlacedKickoffFailed")
                || family.starts_with("RejectPlacedKickoffBeforeAdmission")
            {
                r#", "alpha""#
            } else {
                ""
            };
            branches.push(format!(
                r"model_step_count >= 5 /\ Checked_{family}{phase}({OBLIGATION}{error})"
            ));
        }
        branches.push(format!(
            r#"model_step_count >= 5 /\ Checked_KickoffCancelRequested{phase}("agentidentity_1")"#
        ));
    }
    for phase in PHASES {
        branches.push(format!(r#"model_step_count >= 5 /\ Checked_KickoffCancelRequestedLateArrival{phase}("agentidentity_1")"#));
    }
    // Stop and Complete retain kickoff custody. Completion custody is empty,
    // so their original drain guards remain enabled without changing them.
    for action in [
        r#"BeginPlacedCompletionLifecycleQuiesceFresh("Complete")"#,
        r#"BeginPlacedCompletionLifecycleQuiesceFreshStop("Stop")"#,
        "StopRunning",
        "CompleteRunning",
    ] {
        branches.push(format!(r"model_step_count >= 5 /\ Checked_{action}"));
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
            "  PlacedKickoffCustodyConstraint\n",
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
            .with_context(|| format!("placed-kickoff action {action} missing from catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("placed-kickoff witness did not generate a checked successor for {action}");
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
        destination.join("exclusivity-placed-kickoff-custody.cfg"),
        config,
    )?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "mob-placed-kickoff-custody-witness",
        "exclusivity-placed-kickoff-custody.cfg",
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
    let dir = match verification_metadir("mob-placed-kickoff-custody-inputs", VerifyProfile::Ci) {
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
            .context("placed-kickoff-custody counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "placed-kickoff custody witness: all 88 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: placed-kickoff-custody witness cleanup failed: {error:#}\n"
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
    fn mob_placed_kickoff_custody_profile_preserves_authority_and_requires_successors() {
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
                "  PlacedKickoffCustodyConstraint\n",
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
                        "PlacedKickoffCustodyConstraint =="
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
                &config.replace(
                    "  retained_placed_kickoff_correlations_are_injective_and_live\n",
                    ""
                )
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
        assert_eq!(required_actions().len(), 88);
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
    fn mob_placed_kickoff_custody_tlc_covers_every_required_action() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let found = run(&source(), &schema(), budget());
        println!("{}", found.output);
        assert!(found.result.is_ok(), "{}\n{:?}", found.output, found.result);
    }
    #[test]
    fn mob_placed_kickoff_custody_tlc_requires_after_cancellation_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        let path = dir.path().join("exclusivity.tla");
        let text = fs::read_to_string(&path).expect("companion");
        let action =
            format!("Checked_ResolvePlacedKickoffStartedAfterCancellationRunning({OBLIGATION})");
        assert_eq!(text.matches(&action).count(), 1);
        fs::write(path, text.replace(&action, "FALSE"))
            .expect("omit completion after cancellation");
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
                .contains("ResolvePlacedKickoffStartedAfterCancellationRunning")
        );
    }
    #[test]
    fn mob_placed_kickoff_custody_tlc_replays_host_outcomes_after_cancellation() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        let path = dir.path().join("exclusivity.tla");
        let mut text = fs::read_to_string(&path).expect("companion");
        for outcome in ["Started", "CallbackPending", "Failed"] {
            for replay in ["Replay", "FinalReplay"] {
                for phase in PHASES {
                    let anchor = format!("Checked_ResolvePlacedKickoff{outcome}{replay}{phase}(");
                    // This action appears in Next once; keep its original body
                    // and restrict only the witness branch to the cancelled path.
                    let start = text.find("\nExclusivityNext ==").expect("Next");
                    assert_eq!(text[start..].matches(&anchor).count(), 1);
                    let replacement =
                        format!(r#"("agentidentity_1" \in member_kickoff_cancelled) /\ {anchor}"#);
                    text = format!(
                        "{}{}",
                        &text[..start],
                        text[start..].replace(&anchor, &replacement)
                    );
                }
            }
        }
        fs::write(path, text).expect("restrict replay history");
        let found = capture(dir.path(), budget());
        println!("{}", found.output);
        let coverage = found.result.expect("TLC passes").expect("coverage");
        ensure_coverage(&wrappers(), &coverage)
            .expect("every action including cancelled host replay");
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
    fn mob_placed_kickoff_custody_tlc_requires_partition_preservation() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        mutate_operator(
            &dir.path().join("model.tla"),
            "ResolvePlacedKickoffStartedFreshRunning",
            |body| {
                let update = r"pending_placed_kickoff_outcomes' = (pending_placed_kickoff_outcomes \ {obligation})";
                assert_eq!(body.matches(update).count(), 1);
                body.replace(
                    update,
                    "pending_placed_kickoff_outcomes' = pending_placed_kickoff_outcomes",
                )
            },
        );
        assert_invariant_failure(capture(dir.path(), budget()), INVARIANT);
    }
    #[test]
    fn mob_placed_kickoff_custody_tlc_requires_retained_input_binding() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        mutate_operator(
            &dir.path().join("model.tla"),
            "StartPlacedKickoffFresh",
            |body| {
                let update = "member_kickoff_input_ids' = MapSet(member_kickoff_input_ids, obligation.agent_identity, obligation.input_id)";
                assert_eq!(body.matches(update).count(), 1);
                body.replace(
                    update,
                    "member_kickoff_input_ids' = member_kickoff_input_ids",
                )
            },
        );
        assert_invariant_failure(
            capture(dir.path(), budget()),
            "retained_placed_kickoff_correlations_are_injective_and_live",
        );
    }
    #[test]
    fn mob_placed_kickoff_custody_tlc_detects_cancelled_starting_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        mutate_operator(
            &dir.path().join("model.tla"),
            "KickoffCancelRequestedRunning",
            |body| {
                let update = r"member_kickoff_starting' = (member_kickoff_starting \ {member_id})";
                assert_eq!(body.matches(update).count(), 1);
                body.replace(update, "member_kickoff_starting' = member_kickoff_starting")
            },
        );
        assert_invariant_failure(capture(dir.path(), budget()), PHASE_INVARIANT);

        // The ambiguity check must still detect this defect independently of
        // the newly declared state invariant.
        let config_path = dir.path().join("exclusivity-placed-kickoff-custody.cfg");
        let config = fs::read_to_string(&config_path).expect("config");
        assert_eq!(config.matches(&format!("  {PHASE_INVARIANT}\n")).count(), 1);
        fs::write(
            config_path,
            config.replace(&format!("  {PHASE_INVARIANT}\n"), ""),
        )
        .expect("remove only phase invariant");
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }

    #[test]
    fn mob_placed_kickoff_custody_tlc_detects_pending_starting_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        mutate_operator(
            &dir.path().join("model.tla"),
            "KickoffMarkStarting",
            |body| {
                let update = r"member_kickoff_pending' = (member_kickoff_pending \ {member_id})";
                assert_eq!(body.matches(update).count(), 1);
                body.replace(update, "member_kickoff_pending' = member_kickoff_pending")
            },
        );
        assert_invariant_failure(capture(dir.path(), budget()), PHASE_INVARIANT);
    }
    #[test]
    fn mob_placed_kickoff_custody_tlc_detects_weakened_cancellation_guard() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("directory");
        prepare(&source(), dir.path()).expect("prepare");
        for (file, operator) in [
            (
                "model.tla",
                "ResolvePlacedKickoffStartedAfterCancellationRunning",
            ),
            (
                "exclusivity.tla",
                "GuardEnabled_ResolvePlacedKickoffStartedAfterCancellationRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                let guard = r"((obligation.agent_identity \in member_kickoff_cancelled) = TRUE)";
                assert_eq!(body.matches(guard).count(), 1);
                body.replace(guard, "TRUE")
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }
}
