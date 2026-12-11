//! Supplemental delivery coverage. The usual "alpha" string domain cannot
//! select the literal "terminal" delivery ID used by terminal-delivery arms.

use super::{
    Context, Duration, Path, Result, TlcCapture, TlcCoverageSummary, TlcRunBudget, VerifyProfile,
    bail, fs, machine_exclusivity_transition_names, run_tlc_capture, verification_metadir,
};

const DELIVERY_ACTIONS: &[&str] = &[
    "ApplySucceededDelivery",
    "ObserveSucceededDeliveryAlreadyApplied",
    "ApplySucceededNotificationDelivery",
    "ObserveSucceededNotificationDeliveryAlreadyApplied",
    "ApplyFailedDelivery",
    "ObserveFailedDeliveryAlreadyApplied",
    "ApplyFailedNotificationDelivery",
    "ObserveFailedNotificationDeliveryAlreadyApplied",
    "ApplyCancelledDelivery",
    "ObserveCancelledDeliveryAlreadyApplied",
    "ApplyCancelledNotificationDelivery",
    "ObserveCancelledNotificationDeliveryAlreadyApplied",
    "ApplyWorkerLostDelivery",
    "ObserveWorkerLostDeliveryAlreadyApplied",
    "ApplyWorkerLostNotificationDelivery",
    "ObserveWorkerLostNotificationDeliveryAlreadyApplied",
    "ApplyNeedsAttentionDelivery",
    "ObserveNeedsAttentionDeliveryAlreadyApplied",
    "ApplyNeedsAttentionNotificationDelivery",
    "ObserveNeedsAttentionNotificationDeliveryAlreadyApplied",
];

fn profile(config: &str) -> Result<String> {
    const ORIGINAL: &str = "  StringValues = {\"alpha\"}\n";
    if config.matches(ORIGINAL).count() != 1 {
        bail!("delivery witness requires exactly one original StringValues domain");
    }
    // Both notification IDs and terminal IDs now include the same literal:
    // sequence guards must separate them even when the IDs collide. This is
    // an additional profile; the existing alpha run still executes first.
    Ok(config.replacen(ORIGINAL, "  StringValues = {\"terminal\"}\n", 1))
}

fn ensure_coverage(
    schema: &impl super::ExclusivityProjection,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let wrappers = machine_exclusivity_transition_names(schema)?;
    for action in DELIVERY_ACTIONS {
        let wrapper = wrappers
            .get(*action)
            .with_context(|| format!("delivery witness action {action} missing from catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("delivery witness did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

pub(super) fn run(
    machine_dir: &Path,
    schema: &impl super::ExclusivityProjection,
    budget: TlcRunBudget,
) -> TlcCapture {
    let dir = match verification_metadir("detached-delivery-witness-inputs", VerifyProfile::Ci) {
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
        fs::create_dir_all(&dir)?;
        // The entire generated model and companion remain byte-identical:
        // Init, Next, guards, invariants and CiStateConstraint all survive.
        fs::copy(machine_dir.join("model.tla"), dir.join("model.tla"))?;
        fs::copy(
            machine_dir.join("exclusivity.tla"),
            dir.join("exclusivity.tla"),
        )?;
        let config = fs::read_to_string(machine_dir.join("exclusivity-ci.cfg"))?;
        fs::write(dir.join("exclusivity-ci.cfg"), profile(&config)?)?;
        let capture = run_tlc_capture(
            &dir,
            "detached-delivery-witness",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            TlcRunBudget {
                cap: budget.cap.min(Duration::from_mins(2)),
                ..budget
            },
            true,
        );
        output = capture.output;
        let coverage = capture
            .result?
            .context("delivery witness TLC counters missing")?;
        ensure_coverage(schema, &coverage)?;
        output.push_str("delivery witness: all 20 terminal-phase delivery actions generated checked successors\n");
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: delivery witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic)]
    use super::*;
    use meerkat_machine_schema::MachineSchema;
    use std::collections::BTreeSet;
    use tempfile::tempdir;

    fn schema() -> MachineSchema {
        meerkat_machine_schema::catalog::dsl::dsl_detached_job_machine()
    }

    fn source() -> std::path::PathBuf {
        super::super::repo_root()
            .expect("workspace root")
            .join("specs/machines/detached_job")
    }

    fn budget() -> TlcRunBudget {
        TlcRunBudget {
            workers: 4,
            cap: Duration::from_mins(1),
            gc_threads: Some(4),
            heap_mb: Some(4096),
        }
    }

    #[test]
    fn detached_delivery_profile_preserves_every_other_config_line() {
        let original =
            fs::read_to_string(source().join("exclusivity-ci.cfg")).expect("generated config");
        let updated = profile(&original).expect("supplemental config");
        let differences: Vec<_> = original
            .lines()
            .zip(updated.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(
            differences,
            [(
                "  StringValues = {\"alpha\"}",
                "  StringValues = {\"terminal\"}"
            )]
        );
        assert_eq!(original.lines().count(), updated.lines().count());
        assert!(profile("").is_err());
        assert!(profile(&format!("{original}{original}")).is_err());
        let actual: BTreeSet<_> = schema()
            .transitions
            .iter()
            .filter(|arm| arm.on.variant_str() == "MarkDeliveryApplied")
            .filter(|arm| {
                arm.from.iter().any(|phase| {
                    matches!(
                        phase.as_str(),
                        "Succeeded" | "Failed" | "Cancelled" | "WorkerLost" | "NeedsAttention"
                    )
                })
            })
            .map(|arm| arm.name.to_string())
            .collect();
        assert_eq!(
            actual,
            DELIVERY_ACTIONS
                .iter()
                .map(|name| (*name).to_owned())
                .collect()
        );
    }

    #[test]
    fn detached_delivery_tlc_reaches_all_actions_and_rejects_parent_coverage() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let original = run_tlc_capture(
            &source(),
            "detached-original-control",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            budget(),
            true,
        );
        let coverage = original
            .result
            .expect("original companion passes")
            .expect("original counters");
        let error =
            ensure_coverage(&schema(), &coverage).expect_err("alpha cannot fire terminal arms");
        assert!(error.to_string().contains("ApplySucceededDelivery"));
        let witness = run(&source(), &schema(), budget());
        assert!(
            witness.result.is_ok(),
            "{}\n{:?}",
            witness.output,
            witness.result
        );
        assert!(
            witness
                .output
                .contains("all 20 terminal-phase delivery actions")
        );
    }

    fn remove_sequence_guard(text: &str, operator: &str) -> String {
        let marker = format!("\n{operator}(");
        let start = text.find(&marker).expect("operator");
        let end = start + text[start + 1..].find("\n\n").expect("operator end") + 1;
        let block = &text[start..end];
        let guard = " /\\ (arg_delivery_sequence = terminal_delivery_sequence)";
        assert_eq!(block.matches(guard).count(), 1);
        format!(
            "{}{}{}",
            &text[..start],
            block.replacen(guard, "", 1),
            &text[end..]
        )
    }

    #[test]
    fn detached_delivery_tlc_detects_overlap_that_parent_profile_misses() {
        if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
            return;
        }
        let dir = tempdir().expect("mutant directory");
        for (name, operator) in [
            ("model.tla", "ApplySucceededDelivery"),
            ("exclusivity.tla", "GuardEnabled_ApplySucceededDelivery"),
        ] {
            let original = fs::read_to_string(source().join(name)).expect("generated module");
            fs::write(
                dir.path().join(name),
                remove_sequence_guard(&original, operator),
            )
            .expect("mutant module");
        }
        fs::copy(
            source().join("exclusivity-ci.cfg"),
            dir.path().join("exclusivity-ci.cfg"),
        )
        .expect("original config");
        let missed = run_tlc_capture(
            dir.path(),
            "detached-missed-overlap",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            budget(),
            true,
        );
        assert!(missed.result.is_ok(), "{}", missed.output);
        let found = run(dir.path(), &schema(), budget());
        let error = found
            .result
            .expect_err("supplemental terminal profile must reject overlap");
        assert!(matches!(
            error.downcast_ref::<super::super::TlcRunError>(),
            Some(super::super::TlcRunError::Failed { .. })
        ));
        assert!(
            found
                .output
                .contains("Invariant NoAmbiguousTransition is violated"),
            "{}",
            found.output
        );
    }
}
