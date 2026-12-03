#![allow(clippy::expect_used)]

//! The detached job machine holds whether the host event of a job's end was
//! emitted. A record that a release without that fact wrote reads as
//! untracked, so every transition that commits a terminal phase must write
//! the fact as not emitted: an end this machine commits cannot have been
//! emitted before. The rows walk the machine's definition, so a commit added
//! later is held to the rule without being listed anywhere.

use meerkat_machine_schema::{
    Expr, MachineSchema, TransitionSchema, Update, canonical_machine_schemas,
};

const COMMIT_EFFECT: &str = "TerminalCommitted";
const FACT: &str = "end_host_event";
const NOT_EMITTED: &str = "NotEmitted";

fn detached_job_machine() -> MachineSchema {
    canonical_machine_schemas()
        .into_iter()
        .find(|machine| machine.machine.as_str() == "DetachedJobMachine")
        .expect("DetachedJobMachine")
}

fn commits_a_terminal_phase(transition: &TransitionSchema) -> bool {
    transition
        .emit
        .iter()
        .any(|emit| emit.variant.as_str() == COMMIT_EFFECT)
}

fn names_not_emitted(expr: &Expr) -> bool {
    match expr {
        Expr::NamedVariant { variant, .. } => variant.as_str() == NOT_EMITTED,
        Expr::Variant(variant) => variant == NOT_EMITTED,
        _ => false,
    }
}

fn writes_the_event_as_not_emitted(transition: &TransitionSchema) -> bool {
    transition.updates.iter().any(|update| {
        matches!(
            update,
            Update::Assign { field, expr } if field.as_str() == FACT && names_not_emitted(expr)
        )
    })
}

/// The commits that do not write the fact, by name.
fn commits_without_the_write(machine: &MachineSchema) -> Vec<String> {
    machine
        .transitions
        .iter()
        .filter(|transition| commits_a_terminal_phase(transition))
        .filter(|transition| !writes_the_event_as_not_emitted(transition))
        .map(|transition| transition.name.as_str().to_string())
        .collect()
}

#[test]
fn every_transition_that_commits_a_terminal_phase_writes_the_end_host_event_as_not_emitted() {
    let machine = detached_job_machine();
    let commits = machine
        .transitions
        .iter()
        .filter(|transition| commits_a_terminal_phase(transition))
        .count();
    assert!(
        commits > 0,
        "the machine commits a terminal phase somewhere"
    );
    let missing = commits_without_the_write(&machine);
    assert!(
        missing.is_empty(),
        "these transitions commit a terminal phase and leave the end's host event as the record held it: {missing:?}"
    );
}

/// The check refuses a commit that lost its write: the same walk over a copy
/// of the machine in which one commit's write is taken out names that commit.
#[test]
fn a_commit_without_the_write_is_refused() {
    let mut machine = detached_job_machine();
    let commit = machine
        .transitions
        .iter_mut()
        .find(|transition| commits_a_terminal_phase(transition))
        .expect("a transition that commits a terminal phase");
    let name = commit.name.as_str().to_string();
    commit
        .updates
        .retain(|update| !matches!(update, Update::Assign { field, .. } if field.as_str() == FACT));
    assert_eq!(commits_without_the_write(&machine), vec![name]);
}
