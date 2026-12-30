//! Reach conversation, turn, close and recovery deferrals, delivered replay,
//! assistant playback, worker supersession and close custody/replay using original actions.
//! The ordinary CI profile has no such channel.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const INVARIANT: &str = "live_provider_turn_requires_started_conversation";
const BINDING_INVARIANT: &str = "live_execution_binding_is_complete_and_channel_scoped";
const TERMINAL_INVARIANT: &str = "live_delegation_terminal_is_worker_bound";
const PHASES: &[&str] = &["Idle", "Attached", "Running"];
const REQUIRED_FAMILIES: &[&str] = &[
    "AuthorizeLiveContextAppendDeferredByConversation",
    "ObserveLiveProviderTurnStarted",
    "AuthorizeLiveContextAppendDeferredByTurn",
    "AuthorizeLiveContextAppendDeferredByClose",
    "AuthorizeLiveContextAppendDeferredByRecovery",
    "AuthorizeLiveContextAppendDeliveredReplay",
    "ObserveLiveAssistantTurnStarted",
    "AdvanceLiveAssistantPlaybackSegment",
    "ReplayLiveAssistantPlaybackSegment",
    "SupersedeLiveInteractionWithDelegationCancellation",
    "SupersedeLiveInteractionWithoutDelegationCancellation",
    "RevokeLiveChannelCloseCustody",
    "RevokeLiveChannelCloseCustodyClosedReplay",
];
const RUNNING_CHOICE: &str = r#" \/ Checked_PrepareAttached("sessionid_1", "run_1")"#;
const PENDING_CHANNEL_CHOICE: &str = r#"model_step_count = 7 /\ Checked_ObserveLiveContextDeliveryReadinessAttached("sessionid_1", "channel_a")"#;
const PREFIX: &[&str] = &[
    "Initialize",
    r#"RegisterSessionIdle("sessionid_1", None, {})"#,
    r#"PrepareBindingsIdle("runtime_1", 1, Some(1), None, "sessionid_1", "Session")"#,
    r#"ResolveLiveOpenAdmissionAcceptedAttached("sessionid_1", "channel_a", "identity_1", None)"#,
    r#"ResolveLiveExecutionModeAdmissionAttached("sessionid_1", "channel_a", "profile_1", "FunctionBridge", TRUE, FALSE)"#,
    r#"StageExperimentalLiveExecutionAttached("sessionid_1", "channel_a", "runtime_1", 1, 1, 0, "pending_a")"#,
    r#"RegisterLivePlaybackOwnerAttached("sessionid_1", "channel_a", "runtime_1", 1, 1, "owner_1", "ready_1", "pending_a")"#,
    r#"RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached("sessionid_1", "channel_a", 1, "runtime_1", 1, 1, 0, "activation_a")"#,
];

fn profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("context-deferral witness needs one generated DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches(&format!("  {INVARIANT}\n")).count() != 1
        || config.matches(&format!("  {BINDING_INVARIANT}\n")).count() != 1
        || config.matches(&format!("  {TERMINAL_INVARIANT}\n")).count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
    {
        bail!("context-deferral witness profile or invariant anchor changed");
    }
    let start = companion
        .find("\nExclusivityNext ==")
        .context("next anchor")?;
    let end = start
        + 1
        + companion[start + 1..]
            .find("\n\n")
            .context("next operator boundary")?;
    let constraint = constraint
        .replacen(
            "DeepStateConstraint ==",
            "LiveContextDeferralConstraint ==",
            1,
        )
        .replacen("model_step_count <= 8", "model_step_count <= 24", 1);
    let mut branches: Vec<_> = PREFIX
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ Checked_{action}"))
        .collect();
    branches.push(format!(
        r#"model_step_count = 8 /\ (Checked_Reset \/ Checked_ObserveLiveContextDeliveryReadinessAttached("sessionid_1", "channel_a"){RUNNING_CHOICE})"#
    ));
    // At step seven, keep the staged pending receipt instead of activating.
    branches.push(PENDING_CHANNEL_CHOICE.to_owned());
    for phase in PHASES {
        // A pending receipt and an activation receipt each follow the original
        // custody revocation, close observation, and idempotent close replay.
        for (step, action) in [
            (
                9,
                format!(
                    r#"RevokeLiveChannelCloseCustody{phase}("sessionid_1", "channel_a", Some("pending_a"), None)"#
                ),
            ),
            (
                10,
                format!(r#"RecordLiveCloseClosed{phase}("sessionid_1", "channel_a", 1)"#),
            ),
            (
                11,
                format!(r#"RecordLiveCloseClosed{phase}("sessionid_1", "channel_a", 1)"#),
            ),
        ] {
            branches.push(format!("model_step_count = {step} /\\ Checked_{action}"));
        }
        for receipt in [
            r#"Some("pending_a"), None"#,
            r#"None, Some("activation_a")"#,
        ] {
            branches.push(format!(
                r#"model_step_count >= 11 /\ Checked_RevokeLiveChannelCloseCustodyClosedReplay{phase}("sessionid_1", "channel_a", {receipt})"#
            ));
        }
        // A closed channel no longer admits the readiness observation below.
        // Original settlement actions keep deadlock checking meaningful even
        // when a coverage control removes the close-replay successor.
        for family in ["DeferLiveCloseSettlement", "ResolveLiveCloseSettlement"] {
            branches.push(format!(
                r#"model_step_count >= 11 /\ Checked_{family}{phase}("sessionid_1", "channel_a")"#
            ));
        }
        // The existing original-action delegation path below reaches both
        // StartAuthorized and Running, then a completed worker. Superseding
        // the live worker cancels it; superseding the terminal worker does not.
        for (step, family) in [
            (12, "SupersedeLiveInteractionWithDelegationCancellation"),
            (13, "SupersedeLiveInteractionWithDelegationCancellation"),
            (14, "SupersedeLiveInteractionWithoutDelegationCancellation"),
        ] {
            branches.push(format!(
                r#"model_step_count = {step} /\ Checked_{family}{phase}("sessionid_1", "channel_a", "runtime_1", 1, 1, "interaction_1", "interaction_2", "operation_1", "worker_1")"#
            ));
        }
        // The same original channel binding also admits a provider-initiated
        // assistant turn. Advance and replay two segments without manufacturing
        // a playback map or weakening a guard in the model.
        let playback = [
            format!(
                r#"ObserveLiveAssistantTurnStarted{phase}("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1")"#
            ),
            format!(
                r#"AdvanceLiveAssistantPlaybackSegment{phase}("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1", 0)"#
            ),
            format!(
                r#"ReplayLiveAssistantPlaybackSegment{phase}("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1", 0)"#
            ),
            format!(
                r#"AdvanceLiveAssistantPlaybackSegment{phase}("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1", 1)"#
            ),
            format!(
                r#"ReplayLiveAssistantPlaybackSegment{phase}("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1", 1)"#
            ),
        ];
        branches.extend(
            playback.iter().enumerate().map(|(step, action)| {
                format!("model_step_count = {} /\\ Checked_{action}", step + 9)
            }),
        );
        let actions = [
            format!(
                r#"EnqueueLiveContextRow{phase}("channel_a", "runtime_1", 1, 1, "append_1", 1, "digest_1", "commit_1", "MirrorParentText", "Materializable", "TextChat", "User", None)"#
            ),
            format!(
                r#"AuthorizeLiveContextAppendDeferredByConversation{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
            ),
            format!(
                r#"ObserveLiveProviderTurnStarted{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "provider_turn_1")"#
            ),
            format!(
                r#"AuthorizeLiveContextAppendDeferredByTurn{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
            ),
        ];
        branches.extend(
            actions.iter().enumerate().map(|(step, action)| {
                format!("model_step_count = {} /\\ Checked_{action}", step + 9)
            }),
        );
        // A voiced row starts the conversation. From there it can be held by
        // close, or authorized, delivered and replayed, under original guards.
        for (step, action) in [
            (
                9,
                format!(
                    r#"EnqueueLiveContextRow{phase}("channel_a", "runtime_1", 1, 1, "append_1", 1, "digest_1", "commit_1", "MirrorParentText", "Materializable", "Conversation", "User", None)"#
                ),
            ),
            (
                10,
                format!(
                    r#"RevokeLiveChannelCloseCustody{phase}("sessionid_1", "channel_a", None, Some("activation_a"))"#
                ),
            ),
            (
                11,
                format!(
                    r#"AuthorizeLiveContextAppendDeferredByClose{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
                ),
            ),
            (
                10,
                format!(
                    r#"AuthorizeLiveContextAppend{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
                ),
            ),
            (
                11,
                format!(
                    r#"ResolveLiveContextAppendDelivered{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1, "", 0, "Delivered")"#
                ),
            ),
            (
                12,
                format!(
                    r#"AuthorizeLiveContextAppendDeliveredReplay{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
                ),
            ),
            (
                13,
                format!(
                    r#"RevokeLiveChannelCloseCustody{phase}("sessionid_1", "channel_a", None, Some("activation_a"))"#
                ),
            ),
            (
                14,
                format!(
                    r#"AuthorizeLiveContextAppendDeliveredReplay{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
                ),
            ),
        ] {
            branches.push(format!("model_step_count = {step} /\\ Checked_{action}"));
        }
        // A result-delivery recovery can own the channel before its first
        // context row arrives. Its seed is zero: enqueuing cursor one respects
        // the original rule that new rows must be above every recovery seed.
        let recovery = [
            format!(
                r#"AdmitLiveInteractionDelegation{phase}("sessionid_1", "channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", TRUE, TRUE, TRUE)"#
            ),
            format!(
                r#"ReconcileLiveDelegationTranscriptConfirmed{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", TRUE, TRUE)"#
            ),
            format!(
                r#"AuthorizeLiveDelegationWorkerStart{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", "worker_1", "ExistingMember")"#
            ),
            format!(
                r#"ResolveLiveDelegationWorkerStart{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "worker_1", TRUE)"#
            ),
            format!(
                r#"RecordLiveDelegationWorkerTerminal{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "worker_1", "Completed")"#
            ),
            format!(
                r#"AuthorizeLiveDelegationResultRelease{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1")"#
            ),
            format!(
                r#"AuthorizeLiveDelegationResultDelivery{phase}("channel_a", "runtime_1", 1, 1, "interaction_1", "operation_1", "turn_1", "result_1", "OpenTurn")"#
            ),
            format!(
                r#"ResolveLiveDelegationResultDeliveryAmbiguous{phase}("channel_a", "runtime_1", 1, 1, "operation_1", "result_1", "channel_b", 0, "Ambiguous")"#
            ),
            format!(
                r#"EnqueueLiveContextRow{phase}("channel_a", "runtime_1", 1, 1, "append_1", 1, "digest_1", "commit_1", "MirrorParentText", "Materializable", "Conversation", "User", None)"#
            ),
            format!(
                r#"AuthorizeLiveContextAppendDeferredByRecovery{phase}("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#
            ),
        ];
        branches.extend(
            recovery.iter().enumerate().map(|(step, action)| {
                format!("model_step_count = {} /\\ Checked_{action}", step + 9)
            }),
        );
        // The original readiness observation supplies a continuation for every
        // finite branch, retaining deadlock checking and the 24-step bound.
        branches.push(format!(
            r#"model_step_count >= 9 /\ Checked_ObserveLiveContextDeliveryReadiness{phase}("sessionid_1", "channel_a")"#
        ));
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
            "  LiveContextDeferralConstraint\n",
            1,
        ),
    ))
}

fn ensure_coverage(
    wrappers: &std::collections::BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    for phase in PHASES {
        for family in REQUIRED_FAMILIES {
            let action = format!("{family}{phase}");
            let wrapper = wrappers.get(&action).with_context(|| {
                format!("context-deferral action {action} missing from catalog")
            })?;
            if coverage
                .counts_by_operator
                .get(wrapper)
                .is_none_or(|counts| counts.evaluations == 0)
            {
                bail!("context-deferral witness did not generate a checked successor for {action}");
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
    fs::write(destination.join("exclusivity-context-deferral.cfg"), config)?;
    Ok(())
}

fn capture(dir: &Path, budget: TlcRunBudget) -> TlcCapture {
    run_tlc_capture(
        dir,
        "live-context-deferral-witness",
        "exclusivity-context-deferral.cfg",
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
    let dir = match verification_metadir("live-context-deferral-inputs", VerifyProfile::Ci) {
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
            .context("context-deferral counters missing")?;
        ensure_coverage(&machine_exclusivity_transition_names(schema)?, &coverage)?;
        output.push_str(
            "context-deferral/playback/supersession/close-custody witness: all 39 required actions generated checked successors\n",
        );
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: context-deferral witness cleanup failed: {error:#}\n"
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
            .expect("workspace root")
            .join("specs/machines/meerkat_machine")
    }

    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine()
    }

    fn budget() -> TlcRunBudget {
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        }
    }

    #[test]
    fn live_context_deferral_profile_preserves_model_and_invariants() {
        let dir = tempdir().expect("witness directory");
        prepare(&source(), dir.path()).expect("prepare witness");
        assert_eq!(
            fs::read(source().join("model.tla")).expect("generated witness input"),
            fs::read(dir.path().join("model.tla")).expect("generated witness input")
        );
        let model =
            fs::read_to_string(source().join("model.tla")).expect("generated witness input");
        let companion =
            fs::read_to_string(source().join("exclusivity.tla")).expect("generated witness input");
        let config = fs::read_to_string(source().join("exclusivity-ci.cfg"))
            .expect("generated witness input");
        let (witness, updated) = profile(&model, &companion, &config).expect("profile");
        assert_eq!(
            updated.replace("  LiveContextDeferralConstraint\n", "  CiStateConstraint\n"),
            config
        );
        let start = companion
            .find("\nExclusivityNext ==")
            .expect("generated witness input");
        let end = start
            + 1
            + companion[start + 1..]
                .find("\n\n")
                .expect("generated witness input");
        assert!(witness.starts_with(&companion[..start]));
        assert!(witness.ends_with(&companion[end..]));
        assert!(
            profile(
                &model,
                &companion,
                &config.replace(&format!("  {INVARIANT}\n"), "")
            )
            .is_err()
        );
        assert!(profile(&model, &companion, &format!("{config}{config}")).is_err());
        assert!(
            profile(
                &model,
                &companion,
                &config.replace(&format!("  {TERMINAL_INVARIANT}\n"), "")
            )
            .is_err()
        );
        assert!(
            profile(
                &model,
                &companion,
                &config.replace(&format!("  {BINDING_INVARIANT}\n"), "")
            )
            .is_err()
        );
        assert!(
            profile(
                &model.replace("DeepStateConstraint ==", "OldConstraint =="),
                &companion,
                &config
            )
            .is_err()
        );
        assert!(profile(&model, &format!("{companion}{companion}"), &config).is_err());
        let schema = schema();
        let wrappers = machine_exclusivity_transition_names(&schema).expect("wrappers");
        let mut complete = TlcCoverageSummary::default();
        for phase in PHASES {
            for family in REQUIRED_FAMILIES {
                let wrapper = &wrappers[&format!("{family}{phase}")];
                complete.counts_by_operator.insert(
                    wrapper.clone(),
                    super::super::TlcCoverageCounts {
                        truth_hits: 0,
                        evaluations: 1,
                    },
                );
            }
        }
        ensure_coverage(&wrappers, &complete).expect("every required successor");
        for wrapper in complete.counts_by_operator.keys() {
            let mut missing = complete.clone();
            missing.counts_by_operator.remove(wrapper);
            assert!(
                ensure_coverage(&wrappers, &missing).is_err(),
                "missing {wrapper}"
            );
            missing.counts_by_operator.insert(
                wrapper.clone(),
                super::super::TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: 0,
                },
            );
            assert!(
                ensure_coverage(&wrappers, &missing).is_err(),
                "guard-only {wrapper}"
            );
        }
    }

    #[test]
    fn live_context_deferral_tlc_requires_every_phase() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let positive = run(&source(), &schema(), budget());
        println!("{}", positive.output);
        assert!(
            positive.result.is_ok(),
            "{}\n{:?}",
            positive.output,
            positive.result
        );
        let dir = tempdir().expect("missing phase directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        assert_eq!(original.matches(RUNNING_CHOICE).count(), 1);
        fs::write(path, original.replacen(RUNNING_CHOICE, "", 1)).expect("remove Running path");
        let missing = capture(dir.path(), budget());
        let coverage = missing
            .result
            .expect("the two remaining phases pass TLC")
            .expect("counters");
        let error = ensure_coverage(
            &machine_exclusivity_transition_names(&schema()).expect("wrappers"),
            &coverage,
        )
        .expect_err("must reject missing Running actions");
        assert!(
            error
                .to_string()
                .contains("AuthorizeLiveContextAppendDeferredByConversationRunning")
        );
    }

    #[test]
    fn live_context_deferral_tlc_requires_delivered_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("missing replay directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        let action = r#"Checked_AuthorizeLiveContextAppendDeliveredReplayRunning("channel_a", "runtime_1", 1, 1, "append_1", 0, 1)"#;
        assert_eq!(original.matches(action).count(), 2);
        fs::write(path, original.replace(action, "FALSE")).expect("remove replay paths");
        let missing = capture(dir.path(), budget());
        let coverage = missing
            .result
            .expect("remaining actions pass TLC")
            .expect("counters");
        let error = ensure_coverage(
            &machine_exclusivity_transition_names(&schema()).expect("wrappers"),
            &coverage,
        )
        .expect_err("replay must be covered");
        assert!(
            error
                .to_string()
                .contains("AuthorizeLiveContextAppendDeliveredReplayRunning")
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

    #[test]
    fn live_context_deferral_tlc_requires_playback_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("missing playback directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        let mut changed = original;
        for previous in [0, 1] {
            let action = format!(
                r#"Checked_ReplayLiveAssistantPlaybackSegmentRunning("channel_a", "runtime_1", 1, 1, "assistant_1", "interaction_1", {previous})"#
            );
            assert_eq!(changed.matches(&action).count(), 1);
            changed = changed.replacen(&action, "FALSE", 1);
        }
        fs::write(path, changed).expect("remove Running playback replays");
        let coverage = capture(dir.path(), budget())
            .result
            .expect("remaining branches still pass TLC")
            .expect("counters");
        let error = ensure_coverage(
            &machine_exclusivity_transition_names(&schema()).expect("wrappers"),
            &coverage,
        )
        .expect_err("playback replay is required");
        assert!(
            error
                .to_string()
                .contains("ReplayLiveAssistantPlaybackSegmentRunning")
        );
    }

    #[test]
    fn live_context_deferral_tlc_detects_playback_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("playback overlap directory");
        prepare(&source(), dir.path()).expect("witness");
        for (file, operator) in [
            ("model.tla", "ReplayLiveAssistantPlaybackSegmentRunning"),
            (
                "exclusivity.tla",
                "GuardEnabled_ReplayLiveAssistantPlaybackSegmentRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                let expected = "Some((previous_segment + 1))";
                assert_eq!(body.matches(expected).count(), 1);
                body.replacen(expected, "Some(previous_segment)", 1)
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }

    #[test]
    fn live_context_deferral_tlc_requires_terminal_supersession() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("missing supersession directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("exclusivity.tla");
        let original = fs::read_to_string(&path).expect("companion");
        let action = r#"Checked_SupersedeLiveInteractionWithoutDelegationCancellationRunning("sessionid_1", "channel_a", "runtime_1", 1, 1, "interaction_1", "interaction_2", "operation_1", "worker_1")"#;
        assert_eq!(original.matches(action).count(), 1);
        fs::write(path, original.replacen(action, "FALSE", 1)).expect("remove required successor");
        let coverage = capture(dir.path(), budget())
            .result
            .expect("TLC invariants still pass")
            .expect("counters");
        let error = ensure_coverage(
            &machine_exclusivity_transition_names(&schema()).expect("wrappers"),
            &coverage,
        )
        .expect_err("terminal supersession required");
        assert!(
            error
                .to_string()
                .contains("SupersedeLiveInteractionWithoutDelegationCancellationRunning")
        );
    }

    #[test]
    fn live_context_deferral_tlc_detects_terminal_supersession_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("supersession overlap directory");
        prepare(&source(), dir.path()).expect("witness");
        for (file, operator) in [
            (
                "model.tla",
                "SupersedeLiveInteractionWithDelegationCancellationRunning",
            ),
            (
                "exclusivity.tla",
                "GuardEnabled_SupersedeLiveInteractionWithDelegationCancellationRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                // A terminal worker is admitted by the wrong arm as well as
                // the unchanged WithoutCancellation arm. Catch the actual
                // overlap at the original terminal state, before any update.
                let expected = "Some(\"StartAuthorized\")";
                assert_eq!(body.matches(expected).count(), 1);
                body.replacen(expected, "Some(\"Terminal\")", 1)
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }

    #[test]
    fn live_context_deferral_tlc_reaches_both_close_receipt_forms() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let wrappers = machine_exclusivity_transition_names(&schema()).expect("wrappers");
        for pending in [true, false] {
            let dir = tempdir().expect("one receipt form directory");
            prepare(&source(), dir.path()).expect("witness");
            let path = dir.path().join("exclusivity.tla");
            let original = fs::read_to_string(&path).expect("companion");
            let omitted = if pending {
                format!("Checked_{}", PREFIX[7])
            } else {
                PENDING_CHANNEL_CHOICE.to_owned()
            };
            assert_eq!(original.matches(&omitted).count(), 1);
            fs::write(path, original.replacen(&omitted, "FALSE", 1))
                .expect("select one receipt form");
            let checked = capture(dir.path(), budget());
            let coverage = checked
                .result
                .expect("one receipt path passes TLC")
                .expect("counters");
            for phase in PHASES {
                for family in [
                    "RevokeLiveChannelCloseCustody",
                    "RevokeLiveChannelCloseCustodyClosedReplay",
                ] {
                    let action = format!("{family}{phase}");
                    let count = coverage.counts_by_operator.get(&wrappers[&action]);
                    assert!(
                        count.is_some_and(|count| count.evaluations > 0),
                        "pending={pending}, missing {action}: {}",
                        checked.output
                    );
                }
            }
        }
    }

    #[test]
    fn live_context_deferral_tlc_requires_closed_custody_replay() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("missing close replay directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("exclusivity.tla");
        let mut changed = fs::read_to_string(&path).expect("companion");
        for receipt in [
            r#"Some("pending_a"), None"#,
            r#"None, Some("activation_a")"#,
        ] {
            let action = format!(
                r#"Checked_RevokeLiveChannelCloseCustodyClosedReplayRunning("sessionid_1", "channel_a", {receipt})"#
            );
            assert_eq!(changed.matches(&action).count(), 1);
            changed = changed.replacen(&action, "FALSE", 1);
        }
        fs::write(path, changed).expect("remove required successor");
        let coverage = capture(dir.path(), budget())
            .result
            .expect("invariants and deadlock check still pass")
            .expect("counters");
        let error = ensure_coverage(
            &machine_exclusivity_transition_names(&schema()).expect("wrappers"),
            &coverage,
        )
        .expect_err("closed custody replay is required");
        assert!(
            error
                .to_string()
                .contains("RevokeLiveChannelCloseCustodyClosedReplayRunning")
        );
    }

    #[test]
    fn live_context_deferral_tlc_detects_close_custody_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("custody overlap directory");
        prepare(&source(), dir.path()).expect("witness");
        for (file, operator) in [
            ("model.tla", "RevokeLiveChannelCloseCustodyRunning"),
            (
                "exclusivity.tla",
                "GuardEnabled_RevokeLiveChannelCloseCustodyRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                // The exact receipt and Revoked phase remain after a close.
                // Without this binding guard, both custody arms accept them.
                let binding = r#"((IF (channel_id \in DOMAIN live_channel_session_by_channel) THEN Some((IF channel_id \in DOMAIN live_channel_session_by_channel THEN live_channel_session_by_channel[channel_id] ELSE "None")) ELSE None) = Some(arg_session_id))"#;
                assert_eq!(body.matches(binding).count(), 1);
                body.replacen(binding, "TRUE", 1)
            });
        }
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }

    fn assert_invariant_failure(found: TlcCapture, invariant: &str) {
        let error = found.result.expect_err("reachable mutant must fail TLC");
        assert!(matches!(
            error.downcast_ref::<super::super::TlcRunError>(),
            Some(super::super::TlcRunError::Failed { .. })
        ));
        assert!(
            found
                .output
                .contains(&format!("Invariant {invariant} is violated")),
            "{}",
            found.output
        );
    }

    #[test]
    fn live_context_deferral_tlc_detects_unscoped_binding() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("binding mutant directory");
        prepare(&source(), dir.path()).expect("witness");
        mutate_operator(
            &dir.path().join("model.tla"),
            "RecordLiveWebrtcAnswerAcceptedAndBindExecutionAttached",
            |body| {
                let mut mutated = body.to_owned();
                // Keep all three binding domains equal while adding a key
                // without a channel session. This isolates the scope clause
                // used by the conditional structural proof.
                for (field, value) in [
                    ("live_execution_runtime_id_by_channel", "runtime_id"),
                    ("live_execution_fence_by_channel", "fence_token"),
                    ("live_execution_generation_by_channel", "generation"),
                ] {
                    let rhs = format!("MapSet({field}, channel_id, {value})");
                    let assignment = format!("    /\\ {field}' = {rhs}");
                    assert_eq!(mutated.matches(&assignment).count(), 1);
                    mutated = mutated.replacen(
                        &assignment,
                        &format!("    /\\ {field}' = MapSet({rhs}, \"channel_b\", {value})"),
                        1,
                    );
                }
                mutated
            },
        );
        assert_invariant_failure(capture(dir.path(), budget()), BINDING_INVARIANT);
    }

    #[test]
    fn live_context_deferral_tlc_detects_close_replay_overlap() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("overlap mutant directory");
        prepare(&source(), dir.path()).expect("witness");
        for (file, operator) in [
            (
                "model.tla",
                "AuthorizeLiveContextAppendDeferredByCloseRunning",
            ),
            (
                "exclusivity.tla",
                "GuardEnabled_AuthorizeLiveContextAppendDeferredByCloseRunning",
            ),
        ] {
            mutate_operator(&dir.path().join(file), operator, |body| {
                let mut removed = 0;
                let changed = body
                    .lines()
                    .filter(|line| {
                        if line.starts_with("    /\\ ")
                            && line.contains("live_context_queued_session_by_append")
                            && line.contains("previous_cursor")
                        {
                            removed += 1;
                            false
                        } else {
                            true
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                assert_eq!(removed, 1, "remove only the composite exact queued edge");
                changed
            });
        }
        // The original path delivers a row, closes custody, then replays it.
        // Without the exact queued edge, close deferral also accepts that
        // delivered row. The original replay wrapper must catch the overlap.
        assert_invariant_failure(capture(dir.path(), budget()), "NoAmbiguousTransition");
    }

    #[test]
    fn live_context_deferral_tlc_detects_missing_conversation_start() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("invariant mutant directory");
        prepare(&source(), dir.path()).expect("witness");
        let path = dir.path().join("model.tla");
        let original = fs::read_to_string(&path).expect("model");
        let start = original
            .find("\nObserveLiveProviderTurnStartedRunning(")
            .expect("action")
            + 1;
        let end = start + original[start..].find("\n\n").expect("action boundary");
        let mut assignments = 0;
        let body = original[start..end]
            .lines()
            .map(|line| {
                if line.starts_with("    /\\ live_conversation_started_channels' =") {
                    assignments += 1;
                    "    /\\ UNCHANGED live_conversation_started_channels"
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(assignments, 1);
        fs::write(
            path,
            format!("{}{body}{}", &original[..start], &original[end..]),
        )
        .expect("mutant model");
        let found = capture(dir.path(), budget());
        let error = found
            .result
            .expect_err("missing conversation start must fail");
        assert!(matches!(
            error.downcast_ref::<super::super::TlcRunError>(),
            Some(super::super::TlcRunError::Failed { .. })
        ));
        assert!(
            found
                .output
                .contains(&format!("Invariant {INVARIANT} is violated")),
            "{}",
            found.output
        );
    }
}

#[cfg(test)]
mod closed_invariant_controls;
