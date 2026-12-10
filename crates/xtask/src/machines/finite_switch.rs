//! Controls for explicit finite-switch approval/scoped-conflict priority.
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

fn capture(dir: &Path) -> TlcCapture {
    run_tlc_capture(
        dir,
        "finite-switch-control",
        CONFIG,
        VerifyProfile::Ci,
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(3),
            gc_threads: Some(4),
            heap_mb: Some(10240),
        },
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
