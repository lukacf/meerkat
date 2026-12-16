//! Controls for finite-switch priority and assistant-turn dispatch.
//! Render the current source authority privately; never mutate checked-in models.
//! Every TLC profile starts at canonical Init and uses original actions through
//! the existing Deep bound. Native controls separately cover all three scope
//! sources and the nine constructed baseline-free recovery boundaries.
#![allow(clippy::expect_used)]

use super::*;
use tempfile::tempdir;

const PHASES: &[&str] = &["Idle", "Attached", "Running"];
const CONFIG: &str = "exclusivity-finite-switch.cfg";
const STRINGS: &str = "  StringValues = {\"image_active\", \"switch_probe\", \"model_1\"}\n";
const OUTCOME: &str = "FiniteSwitchOutcome";

#[derive(Clone, Copy, Debug)]
enum Approval {
    Unavailable,
    Denied,
    NotRequired,
    DeniedWithoutReason,
}

impl Approval {
    fn payload(self) -> &'static str {
        match self {
            Self::Unavailable => "TRUE, FALSE, FALSE, None",
            Self::Denied => "TRUE, TRUE, TRUE, Some(\"SafetyHold\")",
            Self::NotRequired => "FALSE, TRUE, FALSE, None",
            Self::DeniedWithoutReason => "TRUE, TRUE, TRUE, None",
        }
    }

    fn family(self) -> &'static str {
        match self {
            Self::Unavailable => "ApprovalUnavailable",
            Self::Denied => "ApprovalDenied",
            Self::NotRequired | Self::DeniedWithoutReason => "ScopedConflict",
        }
    }

    fn denial(self) -> &'static str {
        match self {
            Self::Unavailable => "ApprovalRequiredButUnavailable",
            Self::Denied => "DeniedDuringApproval",
            Self::NotRequired | Self::DeniedWithoutReason => "ScopedOverrideConflict",
        }
    }
}

fn probe(phase: &str, approval: Approval) -> String {
    format!(
        r#"Checked_RequestFiniteSwitchTurn{}{phase}("switch_probe", "model_1", 2, FALSE, {}, FALSE, TRUE, Some("NoHeldEffort"), None)"#,
        approval.family(),
        approval.payload(),
    )
}

fn profile(
    model: &str,
    companion: &str,
    config: &str,
    approval: Approval,
    scoped: bool,
    baseline: bool,
    phases: &[&str],
) -> Result<(String, String)> {
    let constraints: Vec<_> = model
        .lines()
        .filter(|line| line.starts_with("DeepStateConstraint =="))
        .collect();
    let [constraint] = constraints.as_slice() else {
        bail!("finite-switch control needs one generated DeepStateConstraint");
    };
    if constraint.matches("model_step_count <= 8").count() != 1
        || config.matches("  CiStateConstraint\n").count() != 1
        || config.matches("  NoAmbiguousTransition\n").count() != 1
        || config.matches("  StringValues = {}\n").count() != 1
        || config.matches("INVARIANTS\n").count() != 1
        || companion.matches("\nExclusivityNext ==").count() != 1
        || companion.contains("FiniteSwitchConstraint")
        || companion.contains(OUTCOME)
        || phases.is_empty()
        || phases.iter().any(|phase| !PHASES.contains(phase))
        || scoped && !baseline
    {
        bail!("finite-switch control profile anchors changed");
    }
    let start = companion.find("\nExclusivityNext ==").context("next")?;
    let end = start + 1 + companion[start + 1..].find("\n\n").context("next end")?;
    let constraint = constraint.replacen("DeepStateConstraint ==", "FiniteSwitchConstraint ==", 1);
    let mut setup = vec![
        "Checked_Initialize",
        r#"Checked_RegisterSessionIdle("sessionid_1", None, {})"#,
    ];
    if baseline {
        setup.push(r#"Checked_SetModelRoutingBaselineIdle("model_1", FALSE)"#);
    }
    if scoped {
        setup.push(r#"Checked_BeginImageOperationAcceptedIdle("image_active", "model_1", FALSE, FALSE, TRUE, FALSE, None, FALSE, TRUE)"#);
        setup.push(
            r#"Checked_ActivateImageOperationOverrideIdle("image_active", "model_1", FALSE)"#,
        );
    }
    let ready = setup.len();
    let mut branches: Vec<_> = setup
        .iter()
        .enumerate()
        .map(|(step, action)| format!("model_step_count = {step} /\\ {action}"))
        .collect();
    if phases.iter().any(|phase| *phase != "Idle") {
        branches.push(format!(
            r#"model_step_count >= {ready} /\ Checked_PrepareBindingsIdle("runtime_1", 1, Some(1), None, "sessionid_1", "Session")"#
        ));
    }
    if phases.contains(&"Running") {
        branches.push(format!(
            r#"model_step_count >= {} /\ Checked_PrepareAttached("sessionid_1", "run_1")"#,
            ready + 1,
        ));
    }
    for phase in phases {
        // A denial repeats through the original Deep bound, so deadlock
        // checking stays enabled. No forced competing-guard premise: the
        // companion independently counts all enabled arms for this input.
        branches.push(format!(
            "model_step_count >= {ready} /\\ {}",
            probe(phase, approval),
        ));
    }
    let mut witness = companion[..start].to_owned();
    witness.push_str(&format!(
        "\n{constraint}\n\n{OUTCOME} ==\n    \"switch_probe\" \\in DOMAIN model_routing_switch_denials => model_routing_switch_denials[\"switch_probe\"] = \"{}\"\n\nExclusivityNext ==\n",
        approval.denial(),
    ));
    for branch in branches {
        witness.push_str(&format!("    \\/ {branch}\n"));
    }
    witness.push_str(&companion[end..]);
    Ok((
        witness,
        config
            .replacen("  CiStateConstraint\n", "  FiniteSwitchConstraint\n", 1)
            .replacen("  StringValues = {}\n", STRINGS, 1)
            .replacen("INVARIANTS\n", &format!("INVARIANTS\n  {OUTCOME}\n"), 1),
    ))
}

fn schema() -> MachineSchema {
    meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine()
}

fn original() -> &'static meerkat_machine_codegen::MachineVerificationArtifacts {
    static MODEL: std::sync::OnceLock<meerkat_machine_codegen::MachineVerificationArtifacts> =
        std::sync::OnceLock::new();
    MODEL.get_or_init(|| render_machine_verification_artifacts(&schema()).expect("source model"))
}

fn prepare_artifacts(
    dir: &Path,
    artifacts: &meerkat_machine_codegen::MachineVerificationArtifacts,
    approval: Approval,
    scoped: bool,
    baseline: bool,
    phases: &[&str],
) {
    let (witness, config) = profile(
        &artifacts.model,
        &artifacts.exclusivity_model,
        &artifacts.exclusivity_ci_cfg,
        approval,
        scoped,
        baseline,
        phases,
    )
    .expect("finite-switch control profile");
    fs::write(dir.join("model.tla"), &artifacts.model).expect("source model");
    fs::write(dir.join("exclusivity.tla"), witness).expect("scheduled source actions");
    fs::write(dir.join(CONFIG), config).expect("bounded profile");
}

fn prepare(dir: &Path, approval: Approval, scoped: bool, baseline: bool, phases: &[&str]) {
    prepare_artifacts(dir, original(), approval, scoped, baseline, phases);
}

fn budget() -> TlcRunBudget {
    TlcRunBudget {
        workers: 4,
        cap: Duration::from_mins(3),
        gc_threads: Some(4),
        heap_mb: Some(10240),
    }
}

fn capture(dir: &Path) -> TlcCapture {
    run_tlc_capture(
        dir,
        "finite-switch-control",
        CONFIG,
        VerifyProfile::Ci,
        budget(),
        true,
    )
}

fn ensure_coverage(
    coverage: &TlcCoverageSummary,
    approval: Approval,
    phases: &[&str],
) -> Result<()> {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let wrappers = machine_exclusivity_transition_names(&schema)?;
    require_successors(&wrappers, coverage, approval, phases)
}

fn require_successors(
    wrappers: &BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
    approval: Approval,
    phases: &[&str],
) -> Result<()> {
    for phase in phases {
        let action = format!("RequestFiniteSwitchTurn{}{phase}", approval.family());
        let wrapper = wrappers.get(&action).context("finite-switch action")?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("finite-switch control did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

#[test]
fn finite_switch_profiles_preserve_original_authority() {
    let artifacts = original();
    let model = &artifacts.model;
    let companion = &artifacts.exclusivity_model;
    let config = &artifacts.exclusivity_ci_cfg;
    let (witness, generated) = profile(
        model,
        companion,
        config,
        Approval::Denied,
        true,
        true,
        PHASES,
    )
    .expect("profile");
    assert_eq!(
        generated
            .replace("  FiniteSwitchConstraint\n", "  CiStateConstraint\n")
            .replace(STRINGS, "  StringValues = {}\n")
            .replace(&format!("INVARIANTS\n  {OUTCOME}\n"), "INVARIANTS\n"),
        *config,
    );
    let start = companion.find("\nExclusivityNext ==").expect("start");
    let end = start + 1 + companion[start + 1..].find("\n\n").expect("end");
    assert!(witness.starts_with(&companion[..start]));
    assert!(witness.ends_with(&companion[end..]));
    for anchor in [
        "  NoAmbiguousTransition\n",
        "  CiStateConstraint\n",
        "  StringValues = {}\n",
        "INVARIANTS\n",
    ] {
        assert!(
            profile(
                model,
                companion,
                &config.replace(anchor, ""),
                Approval::Denied,
                true,
                true,
                PHASES
            )
            .is_err()
        );
    }
    assert!(
        profile(
            &model.replace("model_step_count <= 8", "model_step_count <= 9"),
            companion,
            config,
            Approval::Denied,
            true,
            true,
            PHASES
        )
        .is_err()
    );
    assert!(
        profile(
            model,
            &format!("{companion}{companion}"),
            config,
            Approval::Denied,
            true,
            true,
            PHASES
        )
        .is_err()
    );
    let dir = tempdir().expect("profile directory");
    prepare(dir.path(), Approval::Denied, true, true, PHASES);
    assert_eq!(
        *model,
        fs::read_to_string(dir.path().join("model.tla")).expect("copied model")
    );
}

#[test]
fn finite_switch_approval_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    // Approval without a scope, ordinary scoped conflict, missing denial reason,
    // and denial before a baseline exists must remain distinct boundaries.
    for (approval, scoped, baseline) in [
        (Approval::Unavailable, false, true),
        (Approval::Denied, false, true),
        (Approval::NotRequired, true, true),
        (Approval::DeniedWithoutReason, true, true),
        (Approval::Denied, false, false),
    ] {
        let dir = tempdir().expect("positive control");
        prepare(dir.path(), approval, scoped, baseline, PHASES);
        let checked = capture(dir.path());
        assert!(
            checked.result.is_ok(),
            "{approval:?}, scoped={scoped}, baseline={baseline}\n{}\n{:?}",
            checked.output,
            checked.result
        );
        let coverage = checked.result.expect("TLC passed").expect("coverage");
        ensure_coverage(&coverage, approval, PHASES)
            .expect("all three phases need real successors");
        println!(
            "finite-switch positive: {approval:?}, scoped={scoped}, baseline={baseline}; Idle/Attached/Running successors and exact denial\n{}",
            checked.output
        );
    }
    // A passing invariant with a missing action is not a positive control.
    let dir = tempdir().expect("missing successor");
    prepare(dir.path(), Approval::Denied, false, true, PHASES);
    let path = dir.path().join("exclusivity.tla");
    let original = fs::read_to_string(&path).expect("companion");
    let omitted = probe("Running", Approval::Denied);
    assert_eq!(original.matches(&omitted).count(), 1);
    fs::write(
        path,
        original.replacen(&omitted, "Checked_ClearSessionLlmStateRunning", 1),
    )
    .expect("omit denial but keep original continuation");
    let checked = capture(dir.path());
    assert!(
        checked.result.is_ok(),
        "{}\n{:?}",
        checked.output,
        checked.result
    );
    let missing = ensure_coverage(
        &checked.result.expect("TLC passed").expect("coverage"),
        Approval::Denied,
        PHASES,
    )
    .expect_err("missing action");
    assert!(
        missing
            .to_string()
            .contains("RequestFiniteSwitchTurnApprovalDeniedRunning")
    );
    println!("finite-switch missing-successor control rejected: {missing}");

    // Each phase has its own positive priority run and its own mutation.
    // Removing only the corresponding new guard restores that precise old
    // overlap; the unrelated exclusion and every update/effect remain intact.
    for approval in [Approval::Unavailable, Approval::Denied] {
        let guard = if matches!(approval, Approval::Unavailable) {
            "approval_unavailable_not_selected"
        } else {
            "approval_denial_not_selected"
        };
        for phase in PHASES {
            let dir = tempdir().expect("priority positive");
            prepare(dir.path(), approval, true, true, &[*phase]);
            let checked = capture(dir.path());
            assert!(
                checked.result.is_ok(),
                "{approval:?} {phase}\n{}\n{:?}",
                checked.output,
                checked.result
            );
            let coverage = checked
                .result
                .expect("priority TLC passed")
                .expect("coverage");
            ensure_coverage(&coverage, approval, &[*phase]).expect("priority successor required");
            println!(
                "finite-switch priority positive: {approval:?} {phase}\n{}",
                checked.output
            );

            let mut mutated = schema();
            let name = format!("RequestFiniteSwitchTurnScopedConflict{phase}");
            let transition = mutated
                .transitions
                .iter_mut()
                .find(|t| t.name.as_str() == name)
                .expect("scoped arm");
            let old = transition.guards.len();
            transition.guards.retain(|g| g.name != guard);
            assert_eq!(transition.guards.len() + 1, old, "remove exactly {guard}");
            let artifacts = render_machine_verification_artifacts(&mutated).expect("mutant model");
            let dir = tempdir().expect("single-guard mutant");
            prepare_artifacts(dir.path(), &artifacts, approval, true, true, &[*phase]);
            let found = capture(dir.path());
            let error = found
                .result
                .expect_err("omitting the priority exclusion must restore ambiguity");
            assert!(
                matches!(
                    error.downcast_ref::<TlcRunError>(),
                    Some(TlcRunError::Failed { .. })
                ),
                "{error:#}"
            );
            assert!(
                found
                    .output
                    .contains("Invariant NoAmbiguousTransition is violated"),
                "{approval:?} {phase}\n{}",
                found.output
            );
            assert!(
                found.output.contains(&format!("/\\ phase = \"{phase}\"")),
                "wrong lifecycle phase\n{}",
                found.output
            );
            assert!(found.output.contains("/\\ ambiguous_transition = TRUE"));
            println!(
                "finite-switch removed-guard control: {guard} {phase}\n{}",
                found.output
            );
        }
    }
}

// A separate witness inside the generated Deep domains. Its counters never
// enter either profile's full-machine census.
const DEEP_CASES: [Approval; 3] = [
    Approval::Unavailable,
    Approval::Denied,
    Approval::NotRequired,
];

const TURN_FAMILIES: [&str; 3] = [
    "AdmitPendingFiniteSwitchTurn",
    "DecrementFiniteSwitchTurn",
    "RestoreConsumedFiniteSwitchTurn",
];

// Select a tuple *inside* the generated quantifiers. Keep every original
// binder, fixed argument, phase test and checked call. A sample removed from
// any domain must lose its successor even if the guard ignores that field.
fn deep_choice(next: &str, sample: &str) -> Result<String> {
    let name = sample.split('(').next().context("Deep action")?;
    let mut lines = next.lines().filter(|line| {
        line.contains(name)
            && line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|token| token == name)
    });
    let line = lines
        .next()
        .with_context(|| format!("missing finite-switch Deep disjunct for {name}"))?;
    if lines.next().is_some() || line.matches("Checked_").count() != 1 {
        bail!("ambiguous finite-switch Deep disjunct for {name}");
    }
    let branch = line.strip_prefix(r"    \/ ").context("Deep disjunct")?;
    let Some((_, values)) = sample.split_once('(') else {
        if branch != sample {
            bail!("expected a bare Deep disjunct for {name}");
        }
        return Ok(branch.to_owned());
    };
    let (binders, args) = branch
        .split_once(&format!(" : {name}("))
        .context("finite-switch Deep binders")?;
    let args = args.strip_suffix(')').context("checked arguments")?;
    let values = values.strip_suffix(')').context("sample arguments")?;
    if !binders.contains(r"\E ") || args.split(", ").count() != values.split(", ").count() {
        bail!("changed finite-switch Deep disjunct for {name}");
    }
    Ok(format!(
        r"{binders} : <<{args}>> = <<{values}>> /\ {name}({args})"
    ))
}

fn deep_profile(
    artifacts: &meerkat_machine_codegen::MachineVerificationArtifacts,
) -> Result<String> {
    const HEADER: &str = "\nExclusivityNext ==\n";
    let companion = &artifacts.exclusivity_model;
    let config = &artifacts.exclusivity_deep_cfg;
    if companion.matches(HEADER).count() != 1
        || !config.starts_with("SPECIFICATION ExclusivitySpec\n")
        || !companion
            .contains(r"ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars")
        || !companion.contains("\nExclusivityInit == Init /\\ ambiguous_transition = FALSE\n")
        || !artifacts
            .model
            .contains("DeepStateConstraint == /\\ model_step_count <= 8 /\\ ")
        || !config.contains("CONSTRAINTS\n  DeepStateConstraint\n")
        || !config.contains("  NoAmbiguousTransition\n")
        || !config.contains("  finite_pending_switch_excludes_active_turn\n")
    {
        bail!("finite-switch Deep anchors changed");
    }
    let (body, rest) = companion.split_once(HEADER).context("Deep next")?;
    let (next, footer) = rest.split_once("\n\n").context("Deep next end")?;
    let mut witness = format!("{body}{HEADER}");
    for (step, sample) in [
        "Checked_Initialize",
        r#"Checked_RegisterSessionIdle("sessionid_1", None, {})"#,
        r#"Checked_SetModelRoutingBaselineIdle("alpha", FALSE)"#,
        r#"Checked_BeginImageOperationAcceptedIdle("sessionid_1", "alpha", FALSE, FALSE, TRUE, FALSE, None, FALSE, TRUE)"#,
        r#"Checked_ActivateImageOperationOverrideIdle("sessionid_1", "alpha", FALSE)"#,
    ].iter().enumerate() {
        let choice = deep_choice(next, sample)?;
        witness.push_str(&format!("    \\/ model_step_count = {step} /\\ {choice}\n"));
    }
    // From the same baseline, choose a finite switch in place of the image
    // operation. One turn reaches restoration and two reach decrement, even
    // in Running, by step eight. Keep the generated request quantifiers.
    for turns in [1, 2] {
        let request = format!(
            r#"Checked_RequestFiniteSwitchTurnAcceptedIdle("alpha", "sessionid_1", {turns}, FALSE, FALSE, TRUE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)"#
        );
        let choice = deep_choice(next, &request)?;
        witness.push_str(&format!("    \\/ model_step_count = 3 /\\ {choice}\n"));
    }
    // The pending path can bind one step earlier than the scoped path.
    for (step, sample) in [
        (
            4,
            r#"Checked_PrepareBindingsIdle("agentruntimeid_1", 1, Some(1), None, "sessionid_1", "Session")"#,
        ),
        (5, r#"Checked_PrepareAttached("sessionid_1", "runid_1")"#),
    ] {
        let choice = deep_choice(next, sample)?;
        let ready = format!(
            r#"((model_step_count = {step} /\ model_routing_pending_switch_request_id = Some("alpha")) \/ (model_step_count = {} /\ model_routing_operation_override_id = Some("sessionid_1")))"#,
            step + 1
        );
        witness.push_str(&format!("    \\/ {ready} /\\ {choice}\n"));
    }
    // Keep each nullary checked action as its original bare disjunct.
    // The generated guards select the phase and the assistant-turn arm.
    for phase in PHASES {
        for family in TURN_FAMILIES {
            let choice = deep_choice(next, &format!("Checked_{family}{phase}"))?;
            witness.push_str(&format!("    \\/ {choice}\n"));
        }
    }
    for (offset, phase) in PHASES.iter().enumerate() {
        let step = 5 + offset;
        for approval in DEEP_CASES {
            let sample = probe(phase, approval)
                .replace("\"switch_probe\"", "\"alpha\"")
                .replace("\"model_1\"", "\"alpha\"");
            let choice = deep_choice(next, &sample)?;
            let denial = approval.denial();
            // Keep each disjunct on one line so TLC's source location
            // identifies a single checked operator.
            let scoped = r#"model_routing_baseline_model = Some("alpha") /\ model_routing_operation_override_id = Some("sessionid_1") /\ "alpha" \notin DOMAIN model_routing_switch_denials"#;
            let mut result = format!(
                r#"phase' = phase /\ model_step_count' = model_step_count + 1 /\ model_routing_switch_terminal'["alpha"] = "Denied" /\ model_routing_switch_denials'["alpha"] = "{denial}""#
            );
            if matches!(approval, Approval::Denied) {
                result.push_str(
                    r#" /\ model_routing_approval_phases'["alpha"] = "Denied" /\ model_routing_approval_parent_kind'["alpha"] = "SwitchTurn" /\ model_routing_switch_approval_reasons'["alpha"] = "SafetyHold""#,
                );
            }
            witness.push_str(&format!(
                "    \\/ model_step_count = {step} /\\ {scoped} /\\ {choice} /\\ Assert(ambiguous_transition' \\/ ({result}), \"FiniteSwitch_{denial}{phase}\")\n"
            ));
        }
        // After the probe or the first decrement/restoration, keep the
        // original deadlock check enabled through the Deep bound.
        let continuation = deep_choice(next, &format!("Checked_ClearSessionLlmState{phase}"))?;
        witness.push_str(&format!(
            "    \\/ model_step_count > {step} /\\ {continuation}\n"
        ));
    }
    witness.push('\n');
    witness.push_str(footer);
    Ok(witness)
}

#[test]
fn deep_finite_switch_keeps_generated_binders_and_rejects_drift() {
    let typed = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let mut source = render_typed_machine_artifacts(&typed)
        .expect("typed authority")
        .verification;
    let witness = deep_profile(&source).expect("Deep profile");
    let (body, rest) = source
        .exclusivity_model
        .split_once("\nExclusivityNext ==\n")
        .expect("next");
    let (next, footer) = rest.split_once("\n\n").expect("footer");
    assert!(witness.starts_with(body) && witness.ends_with(footer));
    let (_, selected) = witness
        .split_once("\nExclusivityNext ==\n")
        .expect("selected");
    let (selected, _) = selected.split_once("\n\n").expect("selected end");
    let mut expected = std::collections::BTreeSet::new();
    for family in [
        "RequestFiniteSwitchTurnApprovalUnavailable",
        "RequestFiniteSwitchTurnApprovalDenied",
        "RequestFiniteSwitchTurnScopedConflict",
        "AdmitPendingFiniteSwitchTurn",
        "DecrementFiniteSwitchTurn",
        "RestoreConsumedFiniteSwitchTurn",
    ] {
        for phase in ["Idle", "Attached", "Running"] {
            expected.insert(format!("Checked_{family}{phase}"));
        }
    }
    // A checked counter must identify just one action on its source line.
    for line in selected.lines() {
        assert_eq!(line.matches("Checked_").count(), 1, "{line}");
        if let Some(action) = line.strip_prefix(r"    \/ Checked_") {
            assert!(next.lines().any(|original| original == line), "{line}");
            assert!(expected.remove(&format!("Checked_{action}")), "{line}");
        } else if line.contains("FiniteSwitch_") {
            let action = line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .find(|name| name.starts_with("Checked_"))
                .expect("probe");
            assert!(expected.remove(action), "{line}");
        }
    }
    assert!(expected.is_empty(), "missing probes {expected:?}");
    assert_eq!(
        selected
            .matches("<<request_id, target_model, turns,")
            .count(),
        11
    );
    assert_eq!(selected.matches(r"\E turns \in 0..2 :").count(), 11);
    for turns in [1, 2] {
        let tuple = format!(
            r#"<<"alpha", "sessionid_1", {turns}, FALSE, FALSE, TRUE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None>> /\ Checked_RequestFiniteSwitchTurnAcceptedIdle("#
        );
        assert_eq!(selected.matches(&tuple).count(), 1);
    }
    let bare = "Checked_RestoreConsumedFiniteSwitchTurnRunning";
    let line = format!("    \\/ {bare}");
    assert!(deep_choice("", bare).is_err());
    assert!(deep_choice(&format!("{line}\n{line}"), bare).is_err());
    assert!(deep_choice(&format!("{line} /\\ Checked_Initialize"), bare).is_err());
    assert!(deep_choice(&format!("{line} /\\ FALSE"), bare).is_err());
    let sample = probe("Running", Approval::Denied);
    let line = rest
        .lines()
        .find(|line| line.contains(" : Checked_RequestFiniteSwitchTurnApprovalDeniedRunning("))
        .expect("Running probe");
    let shared = line.replacen(r"\/ ", r"\/ Checked_Initialize /\ ", 1);
    assert!(deep_choice(&shared, &sample).is_err());
    assert!(deep_choice("", &sample).is_err());
    assert!(deep_choice(&format!("{line}\n{line}"), &sample).is_err());
    assert!(deep_choice(&line.replace("turns, ", ""), &sample).is_err());
    let old = source.exclusivity_deep_cfg.clone();
    for invariant in [
        "NoAmbiguousTransition",
        "finite_pending_switch_excludes_active_turn",
    ] {
        source.exclusivity_deep_cfg = old.replace(&format!("  {invariant}\n"), "");
        assert!(deep_profile(&source).is_err());
    }
}

// Report every missing target. Each negative control must lose exactly its
// designated checked action and still have all seventeen other successors.
fn require_deep_successors(
    wrappers: &BTreeMap<String, String>,
    coverage: &TlcCoverageSummary,
) -> std::result::Result<(), Vec<String>> {
    let mut missing = Vec::new();
    for phase in PHASES {
        let approvals = DEEP_CASES
            .map(|approval| format!("RequestFiniteSwitchTurn{}{phase}", approval.family()));
        let turns = TURN_FAMILIES.map(|family| format!("{family}{phase}"));
        for action in approvals.into_iter().chain(turns) {
            let wrapper = wrappers.get(&action).expect("typed finite-switch action");
            assert_eq!(wrapper, &format!("Checked_{action}"));
            if coverage
                .counts_by_operator
                .get(wrapper)
                .is_none_or(|counts| counts.evaluations == 0)
            {
                missing.push(action);
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

#[test]
fn deep_finite_switch_domain_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let typed = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let rendered = render_typed_machine_artifacts(&typed).expect("typed authority");
    let source = &rendered.verification;
    let witness = deep_profile(source).expect("Deep finite-switch profile");
    let execute = |next: &str| {
        let dir = tempdir().expect("Deep finite-switch directory");
        fs::write(dir.path().join("model.tla"), &source.model).expect("original model");
        fs::write(dir.path().join("exclusivity.tla"), next).expect("scheduled companion");
        fs::write(
            dir.path().join("exclusivity-deep.cfg"),
            &source.exclusivity_deep_cfg,
        )
        .expect("original Deep config");
        let run = run_tlc_capture(
            dir.path(),
            "finite-switch-deep",
            "exclusivity-deep.cfg",
            VerifyProfile::Deep,
            budget(),
            true,
        );
        println!("{}", run.output);
        run.result
            .expect("Deep witness passed TLC")
            .expect("Deep checked counters")
    };
    let wrappers = &rendered.transition_names;
    let mut positive = execute(&witness);
    require_deep_successors(wrappers, &positive).expect("all 18 Deep successors must fire");

    // Exercise the same gate on real coverage without another TLC run.
    let restore = "RestoreConsumedFiniteSwitchTurnRunning";
    positive
        .counts_by_operator
        .remove(&wrappers[restore])
        .expect("Running restore counter");
    assert_eq!(
        require_deep_successors(wrappers, &positive),
        Err(vec![restore.to_owned()])
    );

    // Only the requested tuple changes. The original turn-count domain must
    // prevent the out-of-range request from generating a checked successor.
    let action = "RequestFiniteSwitchTurnApprovalDeniedRunning";
    let line = witness
        .lines()
        .find(|line| line.contains("FiniteSwitch_DeniedDuringApprovalRunning"))
        .expect("Running denial");
    let sample = r#"<<"alpha", "alpha", 2,"#;
    assert_eq!(line.matches(sample).count(), 1);
    let mutant = witness.replacen(
        line,
        &line.replacen(sample, r#"<<"alpha", "alpha", 3,"#, 1),
        1,
    );
    let negative = execute(&mutant);
    assert_eq!(
        require_deep_successors(wrappers, &negative),
        Err(vec![action.to_owned()])
    );
}
