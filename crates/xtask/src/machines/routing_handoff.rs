//! Exercise model-routing handoff decisions and replays from the original Init.
//! Keep the original Init, actions, invariants and canonical sweep; explicit
//! successor requirements survive removal from the static ambiguity baseline.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const PHASES: &[&str] = &["Idle", "Attached", "Running", "Retired"];
const LIVE_FAMILIES: &[&str] = &[
    "ImportCommittedModelRoutingHandoffFirst",
    "ImportCommittedModelRoutingHandoffAlreadyExact",
    "ClaimModelRoutingHandoffImported",
    "ClaimModelRoutingHandoffAlreadyClaimed",
    "ClaimModelRoutingHandoffAlreadyRealized",
    "RealizeModelRoutingHandoffClaimed",
    "RealizeModelRoutingHandoffAlreadyRealized",
    "DenyModelRoutingHandoffPending",
    "DenyModelRoutingHandoffAlreadyDenied",
];
const RETIRED_FAMILIES: &[&str] = &[
    "ImportCommittedModelRoutingHandoffFirst",
    "ImportCommittedModelRoutingHandoffAlreadyExact",
    "ArchiveUnresolvedModelRoutingHandoffPending",
    "ArchiveUnresolvedModelRoutingHandoffAlreadyArchived",
];

fn families(phase: &str) -> &'static [&'static str] {
    if phase == "Retired" {
        RETIRED_FAMILIES
    } else {
        LIVE_FAMILIES
    }
}

// The canonical CI record domain is empty. Supply valid constructor shapes
// only in this witness, without altering the canonical domain census.
const RECORDS: &str = r#"RoutingHandoffRecords == {
    [phase |-> "Imported", originating_run |-> "run_1", target_model |-> "model_1", applied_model |-> None, denial_reason |-> None],
    [phase |-> "Claimed", originating_run |-> "run_1", target_model |-> "model_1", applied_model |-> None, denial_reason |-> None],
    [phase |-> "Realized", originating_run |-> "run_1", target_model |-> "model_1", applied_model |-> Some("applied_1"), denial_reason |-> None],
    [phase |-> "Denied", originating_run |-> "run_1", target_model |-> "model_1", applied_model |-> None, denial_reason |-> Some("CapabilityPolicy")],
    [phase |-> "Archived", originating_run |-> "run_1", target_model |-> "model_1", applied_model |-> None, denial_reason |-> None]
}"#;

fn handoff(phase: &str, family: &str) -> String {
    if family.starts_with("Import") {
        format!(
            r#"\E record \in RoutingHandoffRecords : Checked_{family}{phase}("handoff_1", record)"#
        )
    } else {
        format!(
            r#"\E observed, record \in RoutingHandoffRecords : Checked_{family}{phase}("handoff_1", observed, record)"#
        )
    }
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("routing-handoff witness needs one generated DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains("RoutingHandoffConstraint")
    {
        bail!("routing-handoff witness profile anchors changed");
    }
    let start = companion
        .find("\nExclusivityNext ==")
        .context("next anchor")?;
    let end = start
        + 1
        + companion[start + 1..]
            .find("\n\n")
            .context("next boundary")?;
    let constraint =
        constraint.replacen("DeepStateConstraint ==", "RoutingHandoffConstraint ==", 1);
    let mut branches = vec![
        "Checked_Initialize".to_owned(),
        r#"Checked_RegisterSessionIdle("sessionid_1", None, {})"#.to_owned(),
        r#"Checked_PrepareBindingsIdle("runtime_1", 1, Some(1), None, "sessionid_1", "Session")"#.to_owned(),
        r#"Checked_PrepareAttached("sessionid_1", "run_1")"#.to_owned(),
        // A terminal outcome has no Retired archive continuation. Keep the
        // unresolved retirement paths, without disabling deadlock checking.
        r#"session_id # None /\ (IF "handoff_1" \in DOMAIN model_routing_handoff THEN model_routing_handoff["handoff_1"].phase \in {"Imported", "Claimed"} ELSE TRUE) /\ Checked_RetireRequestedFromIdleUnbound("sessionid_1")"#.to_owned(),
    ];
    for phase in PHASES {
        for family in families(phase) {
            branches.push(handoff(phase, family));
        }
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!(
        "\n{RECORDS}\n\n{constraint}\n\nExclusivityNext ==\n"
    ));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config.replacen("  CiStateConstraint\n", "  RoutingHandoffConstraint\n", 1),
    ))
}

fn ensure_coverage(
    wrappers: &std::collections::BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    for phase in PHASES {
        for family in families(phase) {
            let action = format!("{family}{phase}");
            let wrapper = wrappers
                .get(&action)
                .with_context(|| format!("routing-handoff action {action} missing from catalog"))?;
            if coverage
                .counts_by_operator
                .get(wrapper)
                .is_none_or(|counts| counts.evaluations == 0)
            {
                bail!("routing-handoff witness did not generate a checked successor for {action}");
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
    fs::write(destination.join("exclusivity-routing-handoff.cfg"), config)?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "routing-handoff-witness",
        "exclusivity-routing-handoff.cfg",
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
    let dir = match verification_metadir("routing-handoff-inputs", VerifyProfile::Ci) {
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
            .context("routing-handoff counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "routing-handoff witness: all 31 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: routing-handoff witness cleanup failed: {error:#}\n"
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
            .join("specs/machines/meerkat_machine")
    }
    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine()
    }
    fn budget() -> TlcRunBudget {
        TlcRunBudget::resolve(Some(4), Some(180)).expect("budget")
    }

    #[test]
    fn routing_handoff_profile_preserves_model_and_requires_all_decisions() {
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
            generated.replace("  RoutingHandoffConstraint\n", "  CiStateConstraint\n"),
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
        for phase in PHASES {
            for family in families(phase) {
                let name = &wrappers[&format!("{family}{phase}")];
                // Zero distinct states is legitimate when another payload
                // already generated the same successor; zero successors is not.
                complete.counts_by_operator.insert(
                    name.clone(),
                    TlcCoverageCounts {
                        truth_hits: 0,
                        evaluations: 1,
                    },
                );
            }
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

    // Drop the exact stored-record/observed identity guard from both the
    // original action and its matching guard predicate. All other guards and
    // state updates stay intact, so TLC must find an actual ambiguous pair.
    fn remove_identity_guard(text: &str, operator: &str) -> String {
        let anchor = format!("\n{operator}(");
        assert_eq!(text.matches(&anchor).count(), 1);
        let start = text.find(&anchor).expect("operator") + 1;
        let end = start + text[start..].find("\n\n").expect("operator end");
        let body = &text[start..end];
        let lines: Vec<_> = body
            .lines()
            .filter(|line| line.contains("(observed = record)"))
            .collect();
        assert_eq!(lines.len(), 1, "{operator}");
        assert!(lines[0].contains("model_routing_handoff"));
        format!(
            "{}{}{}",
            &text[..start],
            body.replacen(lines[0], "", 1),
            &text[end..]
        )
    }

    #[test]
    fn routing_handoff_tlc_controls() {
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
        // Missing real action coverage must fail even when TLC invariants pass.
        let dir = tempdir().expect("missing action");
        prepare(&source(), dir.path()).expect("profile");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        let branch = handoff("Running", "RealizeModelRoutingHandoffAlreadyRealized");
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
                .contains("RealizeModelRoutingHandoffAlreadyRealizedRunning")
        );
        for (family, phase) in [
            ("ClaimModelRoutingHandoffAlreadyClaimed", "Running"),
            ("RealizeModelRoutingHandoffAlreadyRealized", "Running"),
            ("DenyModelRoutingHandoffAlreadyDenied", "Running"),
            (
                "ArchiveUnresolvedModelRoutingHandoffAlreadyArchived",
                "Retired",
            ),
        ] {
            let dir = tempdir().expect("overlap regression");
            prepare(&source(), dir.path()).expect("profile");
            let action = format!("{family}{phase}");
            for (file, operator) in [
                ("model.tla", action.clone()),
                ("exclusivity.tla", format!("GuardEnabled_{action}")),
            ] {
                let path = dir.path().join(file);
                let original = fs::read_to_string(&path).expect("original");
                fs::write(path, remove_identity_guard(&original, &operator))
                    .expect("remove identity guard");
            }
            let found = capture(dir.path(), budget());
            let error = found.result.expect_err("restored overlap must fail");
            assert!(matches!(
                error.downcast_ref::<TlcRunError>(),
                Some(TlcRunError::Failed { .. })
            ));
            assert!(
                found
                    .output
                    .contains("Invariant NoAmbiguousTransition is violated"),
                "{family}{phase}\n{}",
                found.output
            );
            println!("detected record identity regression: {family}{phase}");
        }
    }
}

#[cfg(test)]
mod deep_domain_tests;
