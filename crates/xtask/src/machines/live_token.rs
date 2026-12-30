//! Reach every live token admission outcome through the original lifecycle.
//! Keep the canonical sweep and all its invariants; require successors from
//! every family in every phase even after static exclusivity proves the guards.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const PHASES: &[&str] = &["Idle", "Attached", "Running", "Retired", "Stopped"];
const REQUIRED_FAMILIES: &[&str] = &[
    "ResolveLiveWebrtcAnswerAdmissionAccepted",
    "ResolveLiveWebrtcAnswerAdmissionChannelNotBound",
    "ResolveLiveWebrtcAnswerAdmissionTokenNotFound",
    "ResolveLiveWebrtcAnswerAdmissionTokenAlreadyConsumed",
    "ResolveLiveWebrtcAnswerAdmissionTokenChannelMismatch",
    "ResolveLiveWebrtcAnswerAdmissionTokenExpired",
    "ResolveLiveWebsocketTokenAdmissionAccepted",
    "ResolveLiveWebsocketTokenAdmissionChannelNotBound",
    "ResolveLiveWebsocketTokenAdmissionTokenNotFound",
    "ResolveLiveWebsocketTokenAdmissionTokenAlreadyConsumed",
    "ResolveLiveWebsocketTokenAdmissionTokenChannelMismatch",
    "ResolveLiveWebsocketTokenAdmissionTokenExpired",
];
const STRINGS: &str = "  StringValues = {\"token\", \"missing\", \"channel_a\", \"channel_b\"}\n";

fn admission(phase: &str, family: &str) -> String {
    format!(
        r#"model_step_count >= 5 /\ \E channel \in {{"channel_a", "channel_b"}}, token \in {{"token", "missing"}}, observed \in {{2, 4}} : Checked_{family}{phase}("sessionid_1", channel, token, observed)"#
    )
}

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("live-token witness needs one generated DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
        || config.matches("  StringValues = {}\n").count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains("LiveTokenConstraint")
    {
        bail!("live-token witness profile anchors changed");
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
        .replacen("DeepStateConstraint ==", "LiveTokenConstraint ==", 1)
        .replacen("model_step_count <= 8", "model_step_count <= 12", 1);
    // Two token issues plus terminal phases need a 12-step depth; all
    // generated Deep cardinality constraints and invariants are retained.
    let mut branches = vec![
        r"model_step_count = 0 /\ Checked_Initialize".to_owned(),
        r#"model_step_count = 1 /\ Checked_RegisterSessionIdle("sessionid_1", None, {})"#.to_owned(),
        r#"model_step_count = 2 /\ Checked_ResolveLiveOpenAdmissionAcceptedIdle("sessionid_1", "channel_a", "identity_1", None)"#.to_owned(),
        r#"model_step_count = 3 /\ Checked_RecordLiveWebrtcTokenIssuedIdle("sessionid_1", "channel_a", "token", 1, 2)"#.to_owned(),
        r#"model_step_count = 4 /\ Checked_RecordLiveWebsocketTokenIssuedIdle("sessionid_1", "channel_a", "token", 1, 2)"#.to_owned(),
        r#"model_step_count = 5 /\ Checked_PrepareBindingsIdle("runtime_1", 1, Some(1), None, "sessionid_1", "Session")"#.to_owned(),
        r#"model_step_count = 6 /\ Checked_PrepareAttached("sessionid_1", "run_1")"#.to_owned(),
        r#"model_step_count = 5 /\ Checked_RetireRequestedFromIdleUnbound("sessionid_1")"#.to_owned(),
        r"model_step_count = 5 /\ Checked_RuntimeExecutorExitedFromIdle".to_owned(),
    ];
    for phase in PHASES {
        for family in REQUIRED_FAMILIES {
            // Every payload is a real input to the original action. Repeated
            // admissions retain a continuation with deadlock checking enabled.
            branches.push(admission(phase, family));
        }
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!("\n{constraint}\n\nExclusivityNext ==\n"));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config
            .replacen("  CiStateConstraint\n", "  LiveTokenConstraint\n", 1)
            .replacen("  StringValues = {}\n", STRINGS, 1),
    ))
}

fn ensure_coverage(
    wrappers: &std::collections::BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    for phase in PHASES {
        for family in REQUIRED_FAMILIES {
            let action = format!("{family}{phase}");
            let wrapper = wrappers
                .get(&action)
                .with_context(|| format!("live-token action {action} missing from catalog"))?;
            if coverage
                .counts_by_operator
                .get(wrapper)
                .is_none_or(|counts| counts.evaluations == 0)
            {
                bail!("live-token witness did not generate a checked successor for {action}");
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
    fs::write(destination.join("exclusivity-live-token.cfg"), config)?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "live-token-witness",
        "exclusivity-live-token.cfg",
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
    let dir = match verification_metadir("live-token-inputs", VerifyProfile::Ci) {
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
        let coverage = checked.result?.context("live-token counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output
            .push_str("live-token witness: all 60 required actions generated checked successors\n");
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: live-token witness cleanup failed: {error:#}\n"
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
    fn live_token_profile_preserves_model_and_requires_all_admissions() {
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
            generated
                .replace("  LiveTokenConstraint\n", "  CiStateConstraint\n")
                .replace(STRINGS, "  StringValues = {}\n"),
            config
        );
        let start = companion.find("\nExclusivityNext ==").expect("start");
        let end = start + 1 + companion[start + 1..].find("\n\n").expect("end");
        assert!(witness.starts_with(&companion[..start]));
        assert!(witness.ends_with(&companion[end..]));
        for anchor in [
            "  NoAmbiguousTransition\n",
            "  CiStateConstraint\n",
            "  StringValues = {}\n",
        ] {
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
            for family in REQUIRED_FAMILIES {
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
    fn live_token_tlc_controls() {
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
        let branch = admission(
            "Running",
            "ResolveLiveWebrtcAnswerAdmissionTokenAlreadyConsumed",
        );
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
                .contains("ResolveLiveWebrtcAnswerAdmissionTokenAlreadyConsumedRunning")
        );
        // A consumed token with a missing map is not reachable from Init.
        // Native recovery tests cover those states. Here, removing the accepted
        // arm's single-use exclusion creates a reachable overlap for either
        // transport and must be detected by the original-lifecycle witness.
        for (family, transport) in [
            ("ResolveLiveWebrtcAnswerAdmission", "webrtc"),
            ("ResolveLiveWebsocketTokenAdmission", "websocket"),
        ] {
            let guard = format!("~((token \\in live_{transport}_consumed_tokens))");
            let dir = tempdir().expect("overlap regression");
            prepare(&source(), dir.path()).expect("profile");
            let action = format!("{family}AcceptedRunning");
            for (file, operator) in [
                ("model.tla", action.clone()),
                ("exclusivity.tla", format!("GuardEnabled_{action}")),
            ] {
                let path = dir.path().join(file);
                let original = fs::read_to_string(&path).expect("original");
                fs::write(path, remove_guard(&original, &operator, &guard))
                    .expect("remove single-use exclusion");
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
                "{family} {guard}\n{}",
                found.output
            );
            println!("detected reachable overlap mutant: {family}: {guard}");
        }
    }
}
