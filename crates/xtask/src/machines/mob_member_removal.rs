//! Reach event-router member-removal cases through original Mob actions.
//! Destroyed retains only the missing-member case: destruction clears the map.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const PHASES: &[&str] = &["Running", "Stopped", "Completed"];
const IDENTITY: &str = r#""agentidentity_1""#;
const RUNTIME: &str = r#""agentruntimeid_1""#;
const CONSTRAINT: &str = "MemberRemovalWitnessConstraint";
const REFUSAL: &str = "MemberRemovalBoundLiveRefuses";

fn marker(case: &str, phase: &str) -> String {
    format!("Checked_WitnessRemoval{case}{phase}")
}

fn required_markers() -> Vec<String> {
    let mut names = vec![marker("Missing", "Destroyed")];
    for phase in PHASES {
        for case in [
            "Missing",
            "UnboundLive",
            "UnboundGone",
            "BoundGone",
            "BoundLive",
        ] {
            names.push(marker(case, phase));
        }
    }
    names
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|l| l.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("member-removal witness needs one generated Deep constraint");
    };
    if companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains(CONSTRAINT)
        || companion.contains("Checked_WitnessRemoval")
        || companion.contains(REFUSAL)
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
    {
        bail!("member-removal witness profile anchors changed");
    }
    let start = companion
        .find("\nExclusivityNext ==")
        .context("Next anchor")?;
    let end = start + 1 + companion[start + 1..].find("\n\n").context("Next end")?;
    let constraint = constraint.replacen("DeepStateConstraint", CONSTRAINT, 1);
    let live = format!("{RUNTIME} \\in live_runtime_ids");
    let mut branches = vec![
        format!(
            r#"Checked_RecoverRosterMemberRunning({IDENTITY}, {RUNTIME}, 1, 1, "alpha", "TurnDriven", FALSE)"#
        ),
        format!(
            r#"Checked_RecoverMemberSessionBindingFreshRunning({IDENTITY}, {RUNTIME}, "sessionid_1", None)"#
        ),
        format!("Checked_ObserveRuntimeDestroyed({RUNTIME}, 1)"),
        format!("Checked_ObserveRuntimeDestroyedStopped({RUNTIME}, 1)"),
        format!("Checked_ObserveRuntimeDestroyedCompleted({RUNTIME}, 1)"),
        "Checked_StopRunning".into(),
        "Checked_CompleteRunning".into(),
        "Checked_DestroyFromAny".into(),
    ];
    for action in [
        "BeginPlacedCompletionLifecycleQuiesceFresh",
        "BeginPlacedCompletionLifecycleQuiesceFreshStop",
        "BeginPlacedCompletionLifecycleQuiesceStoppedFresh",
        "BeginPlacedCompletionLifecycleQuiesceCompletedFresh",
    ] {
        branches.push(format!(
            "\\E intent \\in PlacedCompletionLifecycleIntentKindValues : Checked_{action}(intent)"
        ));
    }
    let mut definitions = Vec::new();
    let mut refusals = Vec::new();
    for phase in PHASES.iter().copied().chain(["Destroyed"]) {
        let mut cases = vec![("Missing", "TRUE".to_owned(), "Missing")];
        if phase != "Destroyed" {
            cases.extend([
                ("UnboundLive", live.clone(), "Unbound"),
                ("UnboundGone", format!("~({live})"), "Unbound"),
                ("BoundGone", "TRUE".to_owned(), "RuntimeNotLive"),
            ]);
        }
        for (case, condition, arm) in cases {
            let name = marker(case, phase);
            definitions.push(format!("{name} ==\n    /\\ ({condition})\n    /\\ Checked_AuthorizeMobEventRouterMemberRemoval{arm}{phase}({IDENTITY})"));
            branches.push(name);
        }
        if phase != "Destroyed" {
            let name = marker("BoundLive", phase);
            // A plain alias is reported under the original action's name by TLC.
            // Explicit predicates retain the named scenario's own action count.
            definitions.push(format!("{name} ==\n    /\\ (phase = \"{phase}\")\n    /\\ mob_machine_identity_has_session_binding(member_session_bindings, {IDENTITY})\n    /\\ ({live})\n    /\\ Checked_AuthorizeMobEventRouterMemberSubscription{phase}({IDENTITY}, {RUNTIME}, 1)"));
            branches.push(name);
            let guards = ["Missing", "Unbound", "RuntimeNotLive"]
                .map(|arm| {
                    format!(
                        "GuardEnabled_AuthorizeMobEventRouterMemberRemoval{arm}{phase}({IDENTITY})"
                    )
                })
                .join(" \\/ ");
            refusals.push(format!("((phase = \"{phase}\") /\\ ({IDENTITY} \\in DOMAIN identity_to_runtime) /\\ mob_machine_identity_has_session_binding(member_session_bindings, {IDENTITY}) /\\ ({live})) => ~({guards})"));
        }
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!(
        "\n{constraint}\n\n{}\n\n{REFUSAL} ==\n    /\\ {}\n\nExclusivityNext ==\n",
        definitions.join("\n\n"),
        refusals
            .iter()
            .map(|r| format!("({r})"))
            .collect::<Vec<_>>()
            .join("\n    /\\ ")
    ));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    let config = config.replacen("  CiStateConstraint\n", &format!("  {CONSTRAINT}\n"), 1);
    Ok((witness, format!("{config}\nINVARIANT {REFUSAL}\n")))
}

fn missing_markers(coverage: &TlcCoverageSummary) -> Vec<String> {
    required_markers()
        .into_iter()
        .filter(|name| {
            coverage
                .counts_by_operator
                .get(name)
                .is_none_or(|c| c.evaluations == 0)
        })
        .collect()
}

fn ensure_coverage(coverage: &TlcCoverageSummary) -> Result<()> {
    let missing = missing_markers(coverage);
    if !missing.is_empty() {
        bail!(
            "member-removal witness did not generate checked successors for {}",
            missing.join(", ")
        );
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
    fs::write(destination.join("exclusivity-member-removal.cfg"), config)?;
    Ok(())
}

fn capture(directory: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        directory,
        "mob-member-removal-witness",
        "exclusivity-member-removal.cfg",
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
        let wrappers = machine_exclusivity_transition_names(schema)?;
        let mut actions = vec!["AuthorizeMobEventRouterMemberRemovalMissingDestroyed".to_owned()];
        for phase in PHASES {
            for arm in ["Missing", "Unbound", "RuntimeNotLive"] {
                actions.push(format!("AuthorizeMobEventRouterMemberRemoval{arm}{phase}"));
            }
            actions.push(format!("AuthorizeMobEventRouterMemberSubscription{phase}"));
        }
        for action in actions {
            if !wrappers.contains_key(&action) {
                bail!("member-removal witness action {action} missing from catalog");
            }
        }
        let dir = verification_metadir("mob-member-removal-witness-inputs", VerifyProfile::Ci)?;
        directory = Some(dir.clone());
        prepare(source, &dir)?;
        let checked = capture(&dir, budget);
        output = checked.output;
        let coverage = checked
            .result?
            .context("member-removal witness TLC counters missing")?;
        ensure_coverage(&coverage)?;
        output.push_str("member-removal witness: all 13 removal and 3 bound-live scenario actions generated checked successors\n");
        Ok(Some(coverage))
    })();
    if let Some(dir) = directory
        && dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "member-removal witness cleanup failed for {}: {error}\n",
            dir.display()
        ));
    }
    TlcCapture { output, result }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;
    use crate::machines::{TlcCoverageCounts, repo_root};
    use tempfile::tempdir;

    fn source() -> std::path::PathBuf {
        repo_root()
            .expect("root")
            .join("specs/machines/mob_machine")
    }

    fn budget() -> TlcRunBudget {
        TlcRunBudget::resolve(Some(4), Some(180)).expect("budget")
    }

    #[test]
    fn mob_member_removal_profile_preserves_authority_and_requires_scenario_successors() {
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
        let restored = generated
            .replace(&format!("  {CONSTRAINT}\n"), "  CiStateConstraint\n")
            .replace(&format!("\nINVARIANT {REFUSAL}\n"), "");
        assert_eq!(
            restored, config,
            "all original domains and invariants survive"
        );
        let start = companion.find("\nExclusivityNext ==").expect("start");
        let end = start + 1 + companion[start + 1..].find("\n\n").expect("end");
        assert!(witness.starts_with(&companion[..start]));
        assert!(witness.ends_with(&companion[end..]));
        let deep = model
            .lines()
            .find(|l| l.starts_with("DeepStateConstraint =="))
            .expect("Deep constraint");
        assert!(witness.contains(&deep.replacen("DeepStateConstraint", CONSTRAINT, 1)));
        assert!(
            profile(
                &model,
                &companion,
                &config.replace("  NoAmbiguousTransition\n", "")
            )
            .is_err()
        );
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
        assert_eq!(required_markers().len(), 16);
        for missing in required_markers() {
            let mut coverage = TlcCoverageSummary::default();
            for name in required_markers() {
                coverage.counts_by_operator.insert(
                    name.clone(),
                    TlcCoverageCounts {
                        truth_hits: 99,
                        evaluations: u64::from(name != missing),
                    },
                );
            }
            assert_eq!(missing_markers(&coverage), vec![missing.clone()]);
            assert!(
                ensure_coverage(&coverage)
                    .expect_err("every scenario required")
                    .to_string()
                    .contains(&missing)
            );
        }
        assert!(!witness.contains("Checked_WitnessRemovalUnboundLiveDestroyed"));
        assert!(!witness.contains("Checked_WitnessRemovalBoundGoneDestroyed"));
    }

    fn mutate_guard(directory: &Path, phase: &str, remove_bound: bool) {
        for (file, prefix) in [("model.tla", ""), ("exclusivity.tla", "GuardEnabled_")] {
            let path = directory.join(file);
            let text = fs::read_to_string(&path).expect("source");
            let operator =
                format!("\n{prefix}AuthorizeMobEventRouterMemberRemovalRuntimeNotLive{phase}(");
            assert_eq!(text.matches(&operator).count(), 1);
            let start = text.find(&operator).expect("operator") + 1;
            let end = start + text[start..].find("\n\n").expect("operator end");
            let body = &text[start..end];
            let mut lines: Vec<_> = body.lines().collect();
            let indices: Vec<_> = lines
                .iter()
                .enumerate()
                .filter_map(|(i, line)| {
                    let selected = if remove_bound {
                        line.contains("mob_machine_identity_has_session_binding")
                    } else {
                        line.contains("live_runtime_ids") && line.contains("FALSE")
                    };
                    selected.then_some(i)
                })
                .collect();
            assert_eq!(indices.len(), 1);
            if remove_bound {
                lines.remove(indices[0]);
            } else {
                lines[indices[0]] = "    /\\ TRUE";
            }
            // The helper's last guard has no trailing newline in this slice.
            // Rebuild lines so that this control actually changes both files.
            let changed = lines.join("\n");
            assert_ne!(changed, body);
            fs::write(path, format!("{}{changed}{}", &text[..start], &text[end..]))
                .expect("mutated guard");
        }
    }

    #[test]
    fn mob_member_removal_tlc_controls() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let positive = run(
            &source(),
            &meerkat_machine_schema::catalog::dsl::dsl_mob_machine(),
            budget(),
        );
        assert!(
            positive.result.is_ok(),
            "{}\n{:?}",
            positive.output,
            positive.result
        );
        for (name, pattern, removed_count, missing_count) in [
            (
                "no-binding",
                "Checked_RecoverMemberSessionBindingFreshRunning(",
                1,
                6,
            ),
            ("no-runtime-end", "Checked_ObserveRuntimeDestroyed", 3, 6),
            ("no-completion", "Checked_CompleteRunning", 1, 5),
        ] {
            let dir = tempdir().expect("control");
            prepare(&source(), dir.path()).expect("profile");
            let path = dir.path().join("exclusivity.tla");
            let text = fs::read_to_string(&path).expect("companion");
            let selected = |line: &&str| line.starts_with("    \\/ ") && line.contains(pattern);
            assert_eq!(text.lines().filter(selected).count(), removed_count);
            let mutated = text
                .lines()
                .filter(|line| !selected(line))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            fs::write(path, mutated).expect("missing path");
            let checked = capture(dir.path(), budget());
            let coverage = checked
                .result
                .expect("missing-case invariant search finishes")
                .expect("counters");
            let missing = missing_markers(&coverage);
            assert_eq!(missing.len(), missing_count, "{name}: {missing:?}");
            assert!(
                missing.iter().all(|n| match name {
                    "no-binding" => n.contains("BoundGone") || n.contains("BoundLive"),
                    "no-runtime-end" => n.contains("UnboundGone") || n.contains("BoundGone"),
                    "no-completion" => n.ends_with("Completed"),
                    _ => false,
                }),
                "{name}: {missing:?}"
            );
            ensure_coverage(&coverage).expect_err("green invariant search is insufficient");
            eprintln!("member-removal {name}: correctly rejected {missing:?}");
        }
        for phase in PHASES {
            let dir = tempdir().expect("old-guard control");
            prepare(&source(), dir.path()).expect("profile");
            mutate_guard(dir.path(), phase, true);
            let old = capture(dir.path(), budget());
            assert!(old.result.is_err());
            assert!(
                old.output
                    .contains("Invariant NoAmbiguousTransition is violated"),
                "{}",
                old.output
            );
            eprintln!("member-removal old {phase} guard: NoAmbiguousTransition violated");
        }
        let dir = tempdir().expect("refusal control");
        prepare(&source(), dir.path()).expect("profile");
        mutate_guard(dir.path(), "Running", false);
        let accepted = capture(dir.path(), budget());
        assert!(accepted.result.is_err());
        assert!(
            accepted
                .output
                .contains(&format!("Invariant {REFUSAL} is violated")),
            "{}",
            accepted.output
        );
        eprintln!("member-removal bound-live acceptance: {REFUSAL} violated");
    }
}
