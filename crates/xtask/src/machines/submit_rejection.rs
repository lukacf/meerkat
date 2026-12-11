//! Reach Mob submit-work refusal classifications through original recovery
//! and lifecycle actions. Static map congruence never substitutes for checked
//! successors, and no model initializer or invariant is weakened.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const REQUIRED_ACTIONS: &[&str] = &[
    "ResolveSubmitWorkRejectionMemberNotFound",
    "ResolveSubmitWorkRejectionCurrentRuntimeNotLive",
    "ResolveSubmitWorkRejectionStaleFenceToken",
    "ResolveSubmitWorkRejectionRetiringAsMemberNotFound",
    "ResolveSubmitWorkRejectionIdentityMember",
    "ResolveSubmitWorkRejectionIdentityMemberUnreadableName",
    "ResolveSubmitWorkRejectionNotExternallyAddressable",
    "ResolveSubmitWorkRejectionPeerOnlyNotExternallyAddressable",
    "ResolveSubmitWorkRejectionStaleSessionBinding",
];

fn submission(action: &str) -> String {
    format!(
        r#"\E fence \in {{1, 2}}, expected \in {{None, Some("sessionid_2")}}, origin \in {{"External", "Internal", "Ingest"}} : Checked_{action}("agentidentity_1", "agentruntimeid_1", fence, expected, origin)"#
    )
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("submit-rejection witness needs one generated DeepStateConstraint");
    };
    if config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains("SubmitRejectionConstraint")
    {
        bail!("submit-rejection witness profile anchors changed");
    }
    let start = companion
        .find("\nExclusivityNext ==")
        .context("next anchor")?;
    let end = start
        + 1
        + companion[start + 1..]
            .find("\n\n")
            .context("next boundary")?;
    // Retain every generated Deep bound, including its eight-step depth.
    let constraint =
        constraint.replacen("DeepStateConstraint ==", "SubmitRejectionConstraint ==", 1);
    let mut branches = vec![
        r#"model_step_count = 0 /\ Checked_RecoverRosterMemberRunning("agentidentity_1", "agentruntimeid_1", 1, 1, "alpha", "TurnDriven", FALSE)"#.to_owned(),
        r#"model_step_count = 1 /\ Checked_ObserveRuntimeDestroyed("agentruntimeid_1", 1)"#.to_owned(),
        r#"model_step_count = 1 /\ Checked_RecoverRosterMemberRetiringRunning("agentidentity_1", "agentruntimeid_1", 1, 1, None, None)"#.to_owned(),
        r#"model_step_count = 1 /\ Checked_RecoverIdentityEntrySeatedRunning("agentidentity_1", "agentruntimeid_1", "Declared")"#.to_owned(),
        r#"model_step_count = 1 /\ Checked_RecoverCreatedIdentityEntryUnreadableRunning("agentidentity_1", "Unreadable", None)"#.to_owned(),
        r#"model_step_count = 1 /\ Checked_RecoverMemberSessionBindingFreshRunning("agentidentity_1", "agentruntimeid_1", "sessionid_1", None)"#.to_owned(),
    ];
    branches.extend(REQUIRED_ACTIONS.iter().map(|action| submission(action)));
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!("\n{constraint}\n\nExclusivityNext ==\n"));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config.replacen("  CiStateConstraint\n", "  SubmitRejectionConstraint\n", 1),
    ))
}

fn ensure_coverage(
    wrappers: &std::collections::BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    for action in REQUIRED_ACTIONS {
        let wrapper = wrappers
            .get(*action)
            .with_context(|| format!("submit-rejection action {action} missing from catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("submit-rejection witness did not generate a checked successor for {action}");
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
    fs::write(destination.join("exclusivity-submit-rejection.cfg"), config)?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "submit-rejection-witness",
        "exclusivity-submit-rejection.cfg",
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
    let dir = match verification_metadir("submit-rejection-inputs", VerifyProfile::Ci) {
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
            .context("submit-rejection counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "submit-rejection witness: all 9 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: submit-rejection witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;
    use crate::machines::{TlcCoverageCounts, TlcRunError, repo_root};
    use meerkat_machine_schema::MachineSchema;
    use tempfile::tempdir;
    fn source() -> std::path::PathBuf {
        repo_root()
            .expect("root")
            .join("specs/machines/mob_machine")
    }
    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_mob_machine()
    }
    fn budget() -> TlcRunBudget {
        TlcRunBudget::resolve(Some(4), Some(180)).expect("budget")
    }

    #[test]
    fn submit_rejection_profile_preserves_model_and_requires_all_classifications() {
        let dir = tempdir().expect("witness");
        prepare(&source(), dir.path()).expect("profile");
        let model = fs::read_to_string(source().join("model.tla")).expect("model");
        assert_eq!(
            model,
            fs::read_to_string(dir.path().join("model.tla")).expect("copied model")
        );
        let companion = fs::read_to_string(source().join("exclusivity.tla")).expect("companion");
        let config = fs::read_to_string(source().join("exclusivity-ci.cfg")).expect("config");
        let (witness, generated) = profile(&model, &companion, &config).expect("profile");
        assert_eq!(
            generated.replace("  SubmitRejectionConstraint\n", "  CiStateConstraint\n"),
            config
        );
        let start = companion.find("\nExclusivityNext ==").expect("start");
        let end = start + 1 + companion[start + 1..].find("\n\n").expect("end");
        assert!(witness.starts_with(&companion[..start]));
        assert!(witness.ends_with(&companion[end..]));
        for anchor in ["  NoAmbiguousTransition\n", "  CiStateConstraint\n"] {
            assert!(profile(&model, &companion, &config.replace(anchor, "")).is_err());
        }
        assert!(profile(&model, &companion, &format!("{config}{config}")).is_err());
        assert!(
            profile(
                &model.replace("DeepStateConstraint ==", "OldConstraint =="),
                &companion,
                &config
            )
            .is_err()
        );
        assert!(profile(&model, &format!("{companion}{companion}"), &config).is_err());
        let wrappers = machine_exclusivity_transition_names(&schema()).expect("wrappers");
        let mut complete = TlcCoverageSummary::default();
        for action in REQUIRED_ACTIONS {
            complete.counts_by_operator.insert(
                wrappers[*action].clone(),
                TlcCoverageCounts {
                    truth_hits: 0,
                    evaluations: 1,
                },
            );
        }
        ensure_coverage(&wrappers, &complete).expect("all successors required");
        for name in complete.counts_by_operator.keys() {
            let mut missing = complete.clone();
            missing.counts_by_operator.remove(name);
            assert!(
                ensure_coverage(&wrappers, &missing).is_err(),
                "missing {name}"
            );
            missing.counts_by_operator.insert(
                name.clone(),
                TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: 0,
                },
            );
            assert!(
                ensure_coverage(&wrappers, &missing).is_err(),
                "guard-only {name}"
            );
        }
    }

    // Mutate the generated action and its matching exclusivity predicate together.
    fn remove_guard(text: &str, operator: &str, guard: &str) -> String {
        let anchor = format!("\n{operator}(");
        assert_eq!(text.matches(&anchor).count(), 1);
        let start = text.find(&anchor).expect("operator") + 1;
        let end = start + text[start..].find("\n\n").expect("operator end");
        let mut removed = 0;
        let body = text[start..end]
            .lines()
            .filter(|line| {
                if line.starts_with("    /\\ ") && line.contains(guard) {
                    removed += 1;
                    false
                } else {
                    true
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(removed, 1, "{operator}: guard {guard}");
        format!("{}{body}{}", &text[..start], &text[end..])
    }

    #[test]
    fn submit_rejection_tlc_controls() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let wrappers = machine_exclusivity_transition_names(&schema()).expect("wrappers");
        let positive = run(&source(), &schema(), budget());
        assert!(
            positive.result.is_ok(),
            "{}\n{:?}",
            positive.output,
            positive.result
        );
        println!("{}", positive.output);
        let dir = tempdir().expect("missing action");
        prepare(&source(), dir.path()).expect("profile");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        let absent = "ResolveSubmitWorkRejectionStaleSessionBinding";
        let branch = submission(absent);
        assert_eq!(original.matches(&branch).count(), 1);
        fs::write(&path, original.replacen(&branch, "FALSE", 1)).expect("remove action");
        let missing = capture(dir.path(), budget());
        let coverage = missing
            .result
            .expect("remaining paths pass TLC")
            .expect("coverage");
        assert!(
            ensure_coverage(&wrappers, &coverage)
                .expect_err("missing action")
                .to_string()
                .contains(absent)
        );
        // Both mutations admit a real overlap from the original initializer:
        // a live current runtime must not match CurrentRuntimeNotLive; a
        // retiring member's wrong fence must stay in the earlier stale arm.
        for (action, guard) in [
            (
                "ResolveSubmitWorkRejectionCurrentRuntimeNotLive",
                "live_runtime_ids",
            ),
            (
                "ResolveSubmitWorkRejectionRetiringAsMemberNotFound",
                "runtime_fence_tokens",
            ),
        ] {
            let dir = tempdir().expect("overlap regression");
            prepare(&source(), dir.path()).expect("profile");
            for (file, operator) in [
                ("model.tla", action.to_owned()),
                ("exclusivity.tla", format!("GuardEnabled_{action}")),
            ] {
                let path = dir.path().join(file);
                let original = fs::read_to_string(&path).expect("original");
                fs::write(path, remove_guard(&original, &operator, guard))
                    .expect("remove exclusion");
            }
            let found = capture(dir.path(), budget());
            let error = found
                .result
                .expect_err("reachable overlap mutant must fail");
            assert!(matches!(
                error.downcast_ref::<TlcRunError>(),
                Some(TlcRunError::Failed { .. })
            ));
            assert!(
                found
                    .output
                    .contains("Invariant NoAmbiguousTransition is violated"),
                "{action} {guard}\n{}",
                found.output
            );
            println!("detected reachable overlap mutant: {action}: {guard}");
        }
    }
}
