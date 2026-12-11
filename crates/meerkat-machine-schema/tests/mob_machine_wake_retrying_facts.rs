//! Rows for MobMachine's record of a member's last retryable wake.
//!
//! `member_wake_retrying` maps a member to the kind its last retryable wake
//! ended with. Two arms write it, the two that resolve a wake retryable, and
//! it holds only for a member that is Dormant or being woken (the invariant
//! `wake_retrying_members_are_dormant_or_waking`): every arm that takes a
//! member out of that residency ends the record in the same step. A member
//! leaves it in three ways: its materialization is removed, it is set Live,
//! or the materialization map is emptied.
//!
//! The machine's bounded sweep reaches few states and the Rust runtime does
//! not evaluate the machine's invariants, so the rows read the machine's
//! definition: an arm added later that takes a member out of Dormant or
//! Waking and leaves its record, or that writes the record, shows up here.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::{
    Expr, MachineSchema, TransitionSchema, Update, canonical_machine_schemas,
};

const RECORD: &str = "member_wake_retrying";
const RESIDENCY: &str = "member_materialization";

fn mob_machine() -> MachineSchema {
    canonical_machine_schemas()
        .into_iter()
        .find(|machine| machine.machine.as_str() == "MobMachine")
        .expect("the catalog holds MobMachine")
}

fn names(field: &impl std::fmt::Debug, name: &str) -> bool {
    format!("{field:?}") == format!("FieldId(\"{name}\")")
}

/// Whether `value`, printed, holds the quoted name `name`.
fn holds_name(value: &impl std::fmt::Debug, name: &str) -> bool {
    format!("{value:?}").contains(&format!("\"{name}\""))
}

/// How one update takes a member out of Dormant or Waking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaves<'a> {
    /// The member's materialization is removed, under this key.
    Removed(&'a Expr),
    /// The member is set Live, under this key.
    Live(&'a Expr),
    /// The materialization map is assigned as a whole.
    Emptied,
}

fn leaves(update: &Update) -> Option<Leaves<'_>> {
    match update {
        Update::MapRemove { field, key } if names(field, RESIDENCY) => Some(Leaves::Removed(key)),
        Update::MapInsert { field, key, value }
            if names(field, RESIDENCY) && holds_name(value, "Live") =>
        {
            Some(Leaves::Live(key))
        }
        Update::Assign { field, .. } if names(field, RESIDENCY) => Some(Leaves::Emptied),
        _ => None,
    }
}

/// Whether `updates`, one list of an arm (the arm's own, one branch of a
/// condition or the body of a loop), ends the record as `left` asks: for the
/// same key, or for every member.
fn ends_the_record(updates: &[Update], left: Leaves<'_>) -> bool {
    updates.iter().any(|update| match update {
        Update::MapRemove { field, key } if names(field, RECORD) => match left {
            Leaves::Removed(left_key) | Leaves::Live(left_key) => key == left_key,
            Leaves::Emptied => false,
        },
        Update::Assign { field, expr } => names(field, RECORD) && *expr == Expr::EmptyMap,
        _ => false,
    })
}

/// Every update of `updates` that takes a member out of Dormant or Waking,
/// in this list and in every list nested in it, each with whether its own
/// list ends the record with it.
fn leavings<'a>(updates: &'a [Update], found: &mut Vec<(Leaves<'a>, bool)>) {
    for update in updates {
        if let Some(left) = leaves(update) {
            found.push((left, ends_the_record(updates, left)));
        }
        match update {
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                leavings(then_updates, found);
                leavings(else_updates, found);
            }
            Update::ForEach { updates, .. } => leavings(updates, found),
            _ => {}
        }
    }
}

/// Every update of an arm, the ones inside a condition or a loop included.
fn flattened(updates: &[Update]) -> Vec<&Update> {
    let mut all = Vec::new();
    for update in updates {
        all.push(update);
        match update {
            Update::Conditional {
                then_updates,
                else_updates,
                ..
            } => {
                all.extend(flattened(then_updates));
                all.extend(flattened(else_updates));
            }
            Update::ForEach { updates, .. } => all.extend(flattened(updates)),
            _ => {}
        }
    }
    all
}

/// Every arm that removes a member's materialization, sets a member Live or
/// assigns the materialization map ends the record of the retryable wake in
/// the same list of updates: for the same key, or for every member. The
/// counts are lower bounds, so that the row cannot pass by finding nothing.
#[test]
fn every_arm_that_takes_a_member_out_of_dormant_or_waking_ends_its_wake_retrying_record() {
    let machine = mob_machine();
    let (mut removed, mut live, mut emptied) = (0usize, 0usize, 0usize);
    let mut arms = 0usize;
    let mut left_behind = Vec::new();
    for arm in &machine.transitions {
        let mut found = Vec::new();
        leavings(&arm.updates, &mut found);
        if !found.is_empty() {
            arms += 1;
        }
        for (left, ended) in found {
            match left {
                Leaves::Removed(_) => removed += 1,
                Leaves::Live(_) => live += 1,
                Leaves::Emptied => emptied += 1,
            }
            if !ended {
                left_behind.push(format!("{}: {left:?}", arm.name.as_str()));
            }
        }
    }
    println!(
        "UPDATES THAT TAKE A MEMBER OUT OF DORMANT OR WAKING | {removed} removals, {live} to Live, \
         {emptied} of the whole map, in {arms} arms"
    );
    assert!(
        left_behind.is_empty(),
        "an arm takes a member out of Dormant or Waking and leaves its wake retrying record: \
         {left_behind:#?}"
    );
    assert!(
        removed >= 60 && live >= 5 && emptied >= 2,
        "the row read fewer updates than the machine holds: {removed} removals, {live} to Live, \
         {emptied} of the whole map"
    );
}

/// Only the two arms that resolve a wake retryable write a record, and the
/// only assignment of the map is the empty one. Every other arm that names
/// the field removes from it.
#[test]
fn only_the_arms_that_resolve_a_wake_retryable_write_a_wake_retrying_record() {
    let machine = mob_machine();
    let mut writers = Vec::new();
    let mut other_writes = Vec::new();
    for arm in &machine.transitions {
        for update in flattened(&arm.updates) {
            match update {
                Update::MapInsert { field, .. } if names(field, RECORD) => {
                    writers.push(arm.name.as_str());
                }
                Update::MapRemove { field, .. } if names(field, RECORD) => {}
                Update::Assign { field, expr } if names(field, RECORD) => {
                    if *expr != Expr::EmptyMap {
                        other_writes.push(format!("{}: {update:?}", arm.name.as_str()));
                    }
                }
                Update::MapIncrement { field, .. }
                | Update::MapDecrement { field, .. }
                | Update::Increment { field, .. }
                | Update::Decrement { field, .. }
                | Update::SetInsert { field, .. }
                | Update::SetRemove { field, .. }
                | Update::SeqAppend { field, .. }
                | Update::SeqPrepend { field, .. }
                | Update::SeqPopFront { field }
                | Update::SeqRemoveValue { field, .. }
                | Update::SeqRemoveAll { field, .. }
                    if names(field, RECORD) =>
                {
                    other_writes.push(format!("{}: {update:?}", arm.name.as_str()));
                }
                _ => {}
            }
        }
    }
    writers.sort_unstable();
    writers.dedup();
    println!(
        "ARMS THAT WRITE A WAKE RETRYING RECORD | {}",
        writers.join(", ")
    );
    assert_eq!(
        writers,
        [
            "ResolveMemberRevivalRetryableBuildPreparationRunning",
            "ResolveMemberRevivalRetryableRunning",
        ],
        "the arms that write a wake retrying record"
    );
    assert!(
        other_writes.is_empty(),
        "an arm writes the wake retrying record in another way: {other_writes:#?}"
    );
}
