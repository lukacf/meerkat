//! Reach cancellation with context-only, result-only and shared-replacement
//! obligations in each live-capable lifecycle phase, using original actions.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const PHASES: &[&str] = &["Idle", "Attached", "Running", "Retired", "Stopped"];
const SCENARIOS: &[&str] = &["ContextOnly", "ResultOnly", "Both"];
const RUNNING_CHOICE: &str = r#" \/ Checked_PrepareAttached("sessionid_1", "run_1")"#;
const CONTEXT_PRESENT: &str =
    r#""channel_a" \in DOMAIN live_context_recovery_replacement_by_channel"#;
const RESULT_PRESENT: &str =
    r#""channel_a" \in DOMAIN live_result_recovery_replacement_by_channel"#;
const CANCEL_ARGUMENTS: &str =
    r#"("sessionid_1", "channel_a", "channel_b", <<>>, <<>>, <<>>, <<>>, <<>>, <<>>)"#;
// PREFIX and the two resolution calls are inserted from the qualified original trace.
const PREFIX: &[&str] = &[
    "Initialize",
    r#"RegisterSessionIdle("sessionid_1", None, {})"#,
    r#"PrepareBindingsIdle("runtime_1", 1, Some(1), None, "sessionid_1", "Session")"#,
    r#"ResolveLiveOpenAdmissionAcceptedAttached("sessionid_1", "channel_a", "identity_1", None)"#,
    r#"ResolveLiveExecutionModeAdmissionAttached("sessionid_1", "channel_a", "profile_1", "FunctionBridge", TRUE, FALSE)"#,
    r#"StageExperimentalLiveExecutionAttached("sessionid_1", "channel_a", "runtime_1", 1, 1, 0, "pending_a")"#,
    r#"RegisterLivePlaybackOwnerAttached("sessionid_1", "channel_a", "runtime_1", 1, 1, "owner_1", "ready_1", "pending_a")"#,
    r#"RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached("sessionid_1", "channel_a", 1, "runtime_1", 1, 1, 0, "activation_a")"#,
    r#"EnqueueLiveContextRowAttached("channel_a", "runtime_1", 1, 1, "append_1", 1, "digest_1", "commit_1", "MirrorParentText", "Materializable", "Conversation", "User", None)"#,
    r#"AdmitLiveInteractionDelegationAttached("sessionid_1", "channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", TRUE, TRUE, TRUE)"#,
    r#"ReconcileLiveDelegationTranscriptConfirmedAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", TRUE, TRUE)"#,
    r#"AuthorizeLiveDelegationWorkerStartAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", "worker_1", "ExistingMember")"#,
    r#"ResolveLiveDelegationWorkerStartAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "worker_1", TRUE)"#,
    r#"RecordLiveDelegationWorkerTerminalAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "worker_1", "Completed")"#,
    r#"AuthorizeLiveDelegationResultReleaseAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1")"#,
    r#"AuthorizeLiveContextAppendAttached("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#,
    r#"AuthorizeLiveDelegationResultDeliveryAttached("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", "result_1", "OpenTurn")"#,
];
const CONTEXT_RESOLUTION: &str = r#"ResolveLiveContextAppendAmbiguousAttached("channel_a", "runtime_1", 1, 1, "append_1", 0, 1, "channel_b", 1, "Ambiguous")"#;
const RESULT_RESOLUTION: &str = r#"ResolveLiveDelegationResultDeliveryAmbiguousAttached("channel_a", "runtime_1", 1, 1, "operation_1", "result_1", "channel_b", 0, "Ambiguous")"#;

fn readiness(phase: &str) -> String {
    format!(r#"Checked_ObserveLiveContextDeliveryReadiness{phase}("sessionid_1", "channel_a")"#)
}

fn marker(scenario: &str, phase: &str) -> String {
    format!("Checked_WitnessRecovery{scenario}{phase}")
}

fn context_branch() -> String {
    format!(
        "model_step_count = 17 /\\ (Checked_{CONTEXT_RESOLUTION} \\/ {})",
        readiness("Attached")
    )
}

fn result_branch() -> String {
    format!(
        "model_step_count = 18 /\\ ({CONTEXT_PRESENT}) /\\ (Checked_{RESULT_RESOLUTION} \\/ {})",
        readiness("Attached")
    )
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|l| l.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("recovery witness needs one generated DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains("RecoveryCancellationConstraint")
        || companion.contains("Checked_WitnessRecovery")
    {
        bail!("recovery witness profile anchors changed");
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
            "RecoveryCancellationConstraint ==",
            1,
        )
        .replacen("model_step_count <= 8", "model_step_count <= 24", 1);
    let mut branches: Vec<_> = PREFIX
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ Checked_{action}"))
        .collect();
    branches.push(context_branch());
    branches.push(result_branch());
    let result_only = RESULT_RESOLUTION.replacen(
        r#""channel_b", 0, "Ambiguous""#,
        r#""channel_b", 1, "Ambiguous""#,
        1,
    );
    if result_only == RESULT_RESOLUTION {
        bail!("recovery witness result-only revision anchor changed");
    }
    branches.push(format!(
        "model_step_count = 18 /\\ ~({CONTEXT_PRESENT}) /\\ Checked_{result_only}"
    ));
    branches.push(format!(
        r#"model_step_count = 19 /\ (Checked_Reset \/ {} \/ Checked_RetireRequestedFromIdle("sessionid_1") \/ Checked_RuntimeExecutorExitedFromAttached{RUNNING_CHOICE})"#,
        readiness("Attached")
    ));
    let mut definitions = Vec::new();
    for phase in PHASES {
        for (scenario, condition, kind) in [
            (
                "ContextOnly",
                format!("({CONTEXT_PRESENT}) /\\ ~({RESULT_PRESENT})"),
                "Context",
            ),
            (
                "ResultOnly",
                format!("~({CONTEXT_PRESENT}) /\\ ({RESULT_PRESENT})"),
                "DelegationResult",
            ),
            (
                "Both",
                format!("({CONTEXT_PRESENT}) /\\ ({RESULT_PRESENT})"),
                "Context",
            ),
        ] {
            let name = marker(scenario, phase);
            definitions.push(format!("{name} ==\n    /\\ model_step_count = 20\n    /\\ {condition}\n    /\\ Checked_CancelLive{kind}RecoveryObligation{phase}{CANCEL_ARGUMENTS}"));
            branches.push(name);
        }
        // Original readiness keeps a continuation without disabling deadlock checking.
        branches.push(format!("model_step_count >= 21 /\\ {}", readiness(phase)));
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!(
        "\n{constraint}\n\n{}\n\nExclusivityNext ==\n",
        definitions.join("\n\n")
    ));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config.replacen(
            "  CiStateConstraint\n",
            "  RecoveryCancellationConstraint\n",
            1,
        ),
    ))
}

fn ensure_coverage(coverage: &TlcCoverageSummary) -> Result<()> {
    for phase in PHASES {
        for scenario in SCENARIOS {
            let name = marker(scenario, phase);
            if coverage
                .counts_by_operator
                .get(&name)
                .is_none_or(|c| c.evaluations == 0)
            {
                bail!("recovery witness did not generate a checked successor for {name}");
            }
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
        destination.join("exclusivity-recovery-cancellation.cfg"),
        config,
    )?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "recovery-cancellation-witness",
        "exclusivity-recovery-cancellation.cfg",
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
    let mut output = String::new();
    let mut directory = None;
    let result = (|| {
        // A missing canonical arm must be diagnosed before invoking the witness.
        let wrappers = machine_exclusivity_transition_names(schema)?;
        for phase in PHASES {
            for kind in ["Context", "DelegationResult"] {
                let action = format!("CancelLive{kind}RecoveryObligation{phase}");
                if !wrappers.contains_key(&action) {
                    bail!("recovery action {action} missing from catalog");
                }
            }
        }
        let dir = verification_metadir("recovery-cancellation-witness-inputs", VerifyProfile::Ci)?;
        directory = Some(dir.clone());
        prepare(source, &dir)?;
        let checked = capture(&dir, budget);
        output = checked.output;
        let coverage = checked
            .result?
            .context("recovery witness TLC counters missing")?;
        ensure_coverage(&coverage)?;
        output.push_str(
            "recovery witness: all 15 scenario/phase actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if let Some(dir) = directory
        && dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: recovery witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;
    use crate::machines::{TlcCoverageCounts, repo_root};
    use meerkat_machine_schema::MachineSchema;
    use tempfile::tempdir;

    fn source() -> std::path::PathBuf {
        repo_root()
            .expect("root")
            .join("specs/machines/meerkat_machine")
    }
    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine()
    }
    fn budget() -> TlcRunBudget {
        TlcRunBudget::resolve(Some(4), Some(180)).expect("budget")
    }

    #[test]
    fn recovery_cancellation_profile_preserves_model_and_requires_scenario_successors() {
        let dir = tempdir().expect("witness");
        prepare(&source(), dir.path()).expect("profile");
        let model = fs::read_to_string(source().join("model.tla")).expect("model");
        assert_eq!(
            model,
            fs::read_to_string(dir.path().join("model.tla")).expect("copied model")
        );
        let original = fs::read_to_string(source().join("exclusivity.tla")).expect("companion");
        let config = fs::read_to_string(source().join("exclusivity-ci.cfg")).expect("config");
        let (witness, generated) = profile(&model, &original, &config).expect("profile");
        assert_eq!(
            generated.replace(
                "  RecoveryCancellationConstraint\n",
                "  CiStateConstraint\n"
            ),
            config
        );
        let start = original.find("\nExclusivityNext ==").expect("start");
        let end = start + 1 + original[start + 1..].find("\n\n").expect("end");
        assert!(witness.starts_with(&original[..start]));
        assert!(witness.ends_with(&original[end..]));
        assert!(
            profile(
                &model,
                &original,
                &config.replace("  NoAmbiguousTransition\n", "")
            )
            .is_err()
        );
        assert!(profile(&model, &original, &format!("{config}{config}")).is_err());
        assert!(
            profile(
                &model.replace("DeepStateConstraint ==", "OldConstraint =="),
                &original,
                &config
            )
            .is_err()
        );
        assert!(profile(&model, &format!("{original}{original}"), &config).is_err());
        for phase in PHASES {
            for scenario in SCENARIOS {
                let missing = marker(scenario, phase);
                let mut coverage = TlcCoverageSummary::default();
                for p in PHASES {
                    for s in SCENARIOS {
                        let name = marker(s, p);
                        coverage.counts_by_operator.insert(
                            name.clone(),
                            TlcCoverageCounts {
                                truth_hits: 99,
                                evaluations: u64::from(name != missing),
                            },
                        );
                    }
                }
                assert!(
                    ensure_coverage(&coverage)
                        .expect_err("every scenario required")
                        .to_string()
                        .contains(&missing)
                );
            }
        }
    }

    #[test]
    fn recovery_cancellation_tlc_controls() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let positive = run(&source(), &schema(), budget());
        assert!(
            positive.result.is_ok(),
            "{}\n{:?}",
            positive.output,
            positive.result
        );
        let original = fs::read_to_string(source().join("exclusivity.tla")).expect("companion");
        let model = fs::read_to_string(source().join("model.tla")).expect("model");
        let config = fs::read_to_string(source().join("exclusivity-ci.cfg")).expect("config");
        let (witness, _) = profile(&model, &original, &config).expect("profile");
        for (name, from, to, missing_fragment, missing_count) in [
            (
                "missing-running",
                RUNNING_CHOICE.to_owned(),
                String::new(),
                "Running",
                3,
            ),
            (
                "missing-result-only",
                context_branch(),
                format!("model_step_count = 17 /\\ Checked_{CONTEXT_RESOLUTION}"),
                "ResultOnly",
                5,
            ),
            (
                "missing-context-only",
                result_branch(),
                format!(
                    "model_step_count = 18 /\\ ({CONTEXT_PRESENT}) /\\ Checked_{RESULT_RESOLUTION}"
                ),
                "ContextOnly",
                5,
            ),
            (
                "missing-both",
                result_branch(),
                format!(
                    "model_step_count = 18 /\\ ({CONTEXT_PRESENT}) /\\ {}",
                    readiness("Attached")
                ),
                "Both",
                5,
            ),
        ] {
            let dir = tempdir().expect("control");
            prepare(&source(), dir.path()).expect("profile");
            assert_eq!(witness.matches(&from).count(), 1);
            fs::write(
                dir.path().join("exclusivity.tla"),
                witness.replacen(&from, &to, 1),
            )
            .expect("mutant");
            let checked = capture(dir.path(), budget());
            let coverage = checked
                .result
                .expect("missing-case invariant search must finish")
                .expect("counts");
            let missing: Vec<_> = PHASES
                .iter()
                .flat_map(|p| SCENARIOS.iter().map(move |s| marker(s, p)))
                .filter(|n| {
                    coverage
                        .counts_by_operator
                        .get(n)
                        .is_none_or(|c| c.evaluations == 0)
                })
                .collect();
            assert_eq!(missing.len(), missing_count, "{name}: {missing:?}");
            assert!(
                missing.iter().all(|n| n.contains(missing_fragment)),
                "{name}: {missing:?}"
            );
            ensure_coverage(&coverage).expect_err("green invariant search is insufficient");
            eprintln!("recovery control {name}: correctly rejected {missing:?}");
        }
        let dir = tempdir().expect("overlap control");
        prepare(&source(), dir.path()).expect("profile");
        for (file, operator) in [
            (
                "model.tla",
                "CancelLiveDelegationResultRecoveryObligationRunning",
            ),
            (
                "exclusivity.tla",
                "GuardEnabled_CancelLiveDelegationResultRecoveryObligationRunning",
            ),
        ] {
            let path = dir.path().join(file);
            let text = fs::read_to_string(&path).expect("source");
            let start = text.find(&format!("\n{operator}(")).expect("action") + 1;
            let end = start + text[start..].find("\n\n").expect("operator end");
            let body = &text[start..end];
            let lines:Vec<_>=body.lines().filter(|l|l.starts_with("    /\\ (IF ((IF (closing_channel_id \\in DOMAIN live_context_recovery_replacement_by_channel)")).collect();
            assert_eq!(lines.len(), 1);
            let removed = format!("{}\n", lines[0]);
            let mutated = body.replacen(&removed, "", 1);
            assert_ne!(mutated, body);
            fs::write(path, format!("{}{mutated}{}", &text[..start], &text[end..]))
                .expect("old guard");
        }
        let overlap = capture(dir.path(), budget());
        assert!(overlap.result.is_err());
        assert!(
            overlap
                .output
                .contains("Invariant NoAmbiguousTransition is violated"),
            "{}",
            overlap.output
        );
        eprintln!("recovery old Running guard: NoAmbiguousTransition violated as required");
    }
}
