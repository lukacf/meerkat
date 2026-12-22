//! A third starter reservation can be settled within the original Deep bound.
use super::*;

const RESERVE: &str = "ReserveStarterJobEndedTurnReservedIdle";
const KEEP: &str = "SettleStarterJobEndedTurnReservationKeptIdle";
const RELEASE: &str = "SettleStarterJobEndedTurnReservationReleasedIdle";

fn witness(companion: &str) -> String {
    let (head, next) = companion
        .split_once("\nExclusivityNext ==\n")
        .expect("next");
    let (next, tail) = next.split_once("\n\n").expect("next end");
    let branch = |action: &str| {
        let call = format!("Checked_{action}(");
        let mut lines = next.lines().filter(|line| line.contains(&call));
        let text = lines.next().expect("generated dispatch");
        assert!(lines.next().is_none(), "duplicate {action}");
        text.strip_prefix(r"    \/ ").expect("branch")
    };

    // Reserve, keep, reserve, release, reserve. The open ticket is 3 even
    // though the chain is only 2. Retain the generated quantifiers for both
    // final answers. The stutter lets the old domain run to completion too.
    format!(
        r#"{head}
ExclusivityNext ==
    \/ Checked_Initialize
    \/ model_step_count \in {{1, 3, 5}} /\ ({reserve})
    \/ model_step_count \in {{2, 6}} /\ ({keep})
       /\ Assert(~starter_turn_reservation_open' /\ starter_continuation_chain' = starter_continuation_chain, "keep")
    \/ model_step_count \in {{4, 6}} /\ ({release})
       /\ Assert(~starter_turn_reservation_open' /\ starter_continuation_chain' = starter_continuation_chain - 1, "release")
    \/ model_step_count = 6
       /\ Assert(starter_turn_reservation_open /\ starter_turn_reservation_serial = 3
                 /\ starter_continuation_chain = 2
                 /\ ~GuardEnabled_SettleStarterJobEndedTurnReservationKeptIdle(1, TRUE)
                 /\ ~GuardEnabled_SettleStarterJobEndedTurnReservationReleasedIdle(2, FALSE), "third ticket")
       /\ UNCHANGED exclusivity_vars
    \/ model_step_count = 7 /\ UNCHANGED exclusivity_vars

{tail}"#,
        reserve = branch(RESERVE),
        keep = branch(KEEP),
        release = branch(RELEASE),
    )
}

#[test]
fn starter_settlement_uses_the_current_ticket_in_every_generated_phase() {
    let artifacts = rendered(&schema()).verification;
    for (source, prefix) in [
        (&artifacts.model, ""),
        (&artifacts.exclusivity_model, "Checked_"),
    ] {
        for phase in ["Idle", "Attached", "Running"] {
            for (action, committed) in [("Kept", "TRUE"), ("Released", "FALSE")] {
                let name = format!("SettleStarterJobEndedTurnReservation{action}{phase}");
                let call = format!(
                    r"\E reservation \in {{starter_turn_reservation_serial}} : {prefix}{name}(reservation, {committed})"
                );
                assert_eq!(source.matches(&call).count(), 1, "{prefix}{name}");
            }
        }
    }
    let checked = witness(&artifacts.exclusivity_model);
    assert_eq!(
        checked
            .matches(r"\E reservation \in {starter_turn_reservation_serial}")
            .count(),
        2
    );
}

#[test]
fn starter_settlement_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let mut components = schema();
    for (name, answers) in [("starter-current", 2), ("starter-default", 1)] {
        let artifacts = rendered(&components).verification;
        let coverage = execute(
            name,
            &artifacts.model,
            &witness(&artifacts.exclusivity_model),
            &artifacts.exclusivity_deep_cfg,
        )
        .result
        .expect("Deep starter invariants and settlement outcomes")
        .expect("coverage");
        // Both controls reach the third reserve. The default unsigned sample
        // permits only the first keep and second release.
        for (action, count) in [(RESERVE, 3), (KEEP, answers), (RELEASE, answers)] {
            let hits = &coverage.counts_by_operator[&format!("Checked_{action}")];
            assert_eq!(
                (hits.truth_hits, hits.evaluations),
                (count, count),
                "{name}: {action}"
            );
        }
        components.input_field_domains.retain(|d| {
            d.input.as_str() != "SettleStarterJobEndedTurnReservation"
                || d.field.as_str() != "reservation"
        });
    }
}
