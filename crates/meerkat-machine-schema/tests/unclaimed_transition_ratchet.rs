//! Ratchet on unclaimed transitions.
//!
//! The canonical coverage catalog validates in the mode that allows an entry
//! with no code anchor and no scenario ("honestly unclaimed"), and the
//! generated mapping pages print such an entry as `(unclaimed)`. Nothing
//! refused a new transition that no anchor and no scenario claims.
//!
//! This row holds the line: for every canonical machine, the number of
//! transitions that neither a code anchor nor a scenario claims equals the
//! figure in the table below. A machine that is not in the table has the
//! figure zero.
//!
//! A change that adds a transition claims it by an anchor or a scenario in
//! `catalog/coverage.rs`, or raises its own machine's figure in the same
//! change and names the old and the new count in its pull request. A change
//! that claims transitions lowers its machine's figure in the same change. No
//! change edits another machine's figure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::BTreeMap;

use meerkat_machine_schema::canonical_machine_coverage_manifests;

/// Transitions with no code anchor and no scenario, per canonical machine.
///
/// When two changes edit the same machine's figure and meet at a merge, the
/// one that merges second recounts on the merged tree and writes the figure
/// this row prints.
const UNCLAIMED_TRANSITIONS: &[(&str, usize)] = &[
    ("AuthMachine", 106),
    ("DetachedJobMachine", 36),
    ("ForkedParticipantLifecycleMachine", 103),
    ("GrantAuthorityMachine", 2),
    ("MeerkatMachine", 3104),
    ("MobMachine", 1779),
    ("OccurrenceLifecycleMachine", 180),
    ("RuntimeDeliveryMachine", 15),
    ("ScheduleLifecycleMachine", 11),
    ("SessionDocumentMachine", 64),
    ("SessionTurnAdmissionMachine", 6),
    ("TemporaryCouncilLifecycleMachine", 65),
    ("WorkAttentionLifecycleMachine", 9),
    ("WorkExecutionLifecycleMachine", 21),
    ("WorkGraphLifecycleMachine", 106),
    ("WorkWaitLifecycleMachine", 18),
];

/// Transitions of each machine that neither an anchor nor a scenario claims.
fn unclaimed_transition_counts() -> BTreeMap<String, usize> {
    canonical_machine_coverage_manifests()
        .into_iter()
        .map(|manifest| {
            let unclaimed = manifest
                .transition_coverage
                .iter()
                .filter(|entry| entry.anchor_ids.is_empty() && entry.scenario_ids.is_empty())
                .count();
            (manifest.machine.as_str().to_owned(), unclaimed)
        })
        .collect()
}

/// The differences between the counted figures and a table, one line each.
fn ratchet_findings(counted: &BTreeMap<String, usize>, table: &[(&str, usize)]) -> Vec<String> {
    let allowed: BTreeMap<&str, usize> = table.iter().copied().collect();
    let mut findings = Vec::new();
    for (machine, count) in counted {
        let figure = allowed.get(machine.as_str()).copied().unwrap_or(0);
        if *count > figure {
            findings.push(format!(
                "{machine}: {count} transitions have no code anchor and no scenario, the table \
                 allows {figure}: claim the new transition by an anchor or a scenario, or raise \
                 {machine} to {count} in this change and name it in the pull request"
            ));
        } else if *count < figure {
            findings.push(format!(
                "{machine}: {count} transitions have no code anchor and no scenario, the table \
                 still says {figure}: lower the figure to {count}"
            ));
        }
    }
    for (machine, figure) in table {
        if !counted.contains_key(*machine) {
            findings.push(format!(
                "{machine}: the table holds the figure {figure} for a machine the catalog does \
                 not have: remove its line"
            ));
        }
    }
    findings
}

#[test]
fn no_machine_gains_an_unclaimed_transition() {
    let counted = unclaimed_transition_counts();
    let findings = ratchet_findings(&counted, UNCLAIMED_TRANSITIONS);
    assert!(
        findings.is_empty(),
        "unclaimed transition ratchet:\n{}\ncounted now: {:?}",
        findings.join("\n"),
        counted
            .iter()
            .filter(|(_, count)| **count > 0)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_table_names_each_machine_once_and_no_zero_figure() {
    let mut seen = BTreeMap::new();
    for (machine, figure) in UNCLAIMED_TRANSITIONS {
        assert!(
            seen.insert(*machine, *figure).is_none(),
            "{machine} stands twice in the table"
        );
        assert!(
            *figure > 0,
            "{machine} has the figure zero: a machine with no unclaimed transition has no line"
        );
    }
}

#[test]
fn the_ratchet_refuses_a_rise_a_stale_figure_and_an_unknown_machine() {
    let counted: BTreeMap<String, usize> = [("AMachine".to_owned(), 3), ("BMachine".to_owned(), 0)]
        .into_iter()
        .collect();
    assert!(ratchet_findings(&counted, &[("AMachine", 3)]).is_empty());
    let rise = ratchet_findings(&counted, &[("AMachine", 2)]);
    assert_eq!(rise.len(), 1, "{rise:?}");
    assert!(rise[0].contains("the table allows 2"), "{rise:?}");
    assert!(rise[0].contains("or raise AMachine to 3"), "{rise:?}");
    let unlisted = ratchet_findings(&counted, &[]);
    assert_eq!(unlisted.len(), 1, "{unlisted:?}");
    assert!(unlisted[0].contains("the table allows 0"), "{unlisted:?}");
    let stale = ratchet_findings(&counted, &[("AMachine", 4)]);
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert!(stale[0].contains("lower the figure to 3"), "{stale:?}");
    let unknown = ratchet_findings(&counted, &[("AMachine", 3), ("CMachine", 1)]);
    assert_eq!(unknown.len(), 1, "{unknown:?}");
    assert!(unknown[0].contains("remove its line"), "{unknown:?}");
}
