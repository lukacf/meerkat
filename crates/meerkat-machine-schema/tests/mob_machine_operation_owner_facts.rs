//! Rows for MobMachine's two facts about a member's operation owner.
//!
//! `member_operation_owner_ended` (the mark: the registration of the session
//! a member reports its dispatched work to ended, and its host has not
//! released it since) and `member_released_from_owner` are sets of
//! identities. The mark follows the member until its host releases it or the
//! identity's life ends: no seat ends it. The release follows the member's
//! seat record: a seat of an identity entry's member (which writes a new
//! seat record) starts without it, and a rotation or a respawn keeps it.
//! Every arm that ends an identity removes both, and the mob's clears clear
//! them.
//!
//! The mark refuses a wake by an effect of its own, never by a wake verdict:
//! the wake refusal kind keeps the values it was released with.
//!
//! A member never holds both facts: the mark is set only for a member that
//! holds no release, and a release removes the mark in its own step. So
//! "marked" reads as "marked and not released" wherever an arm asks it.
//! Every arm that opens a wake attempt over a member asks about the mark,
//! and so does every arm that records resume work for one: the explicit
//! resume's member authorization answers a marked member, in any residency
//! phase, by an effect of its own, and neither reserves nor joins it. The
//! mark refuses what is opened after it; an attempt in flight ends by
//! itself.
//!
//! The replay signals of the two facts, of a seat's beginning and of the kept
//! mob are replay only: each of their arms is taken only while the member
//! plan is not sealed. The recovery of a marked member's session binding is
//! not replay only: its signal is also sent on a running mob after the seal.
//!
//! Twelve rows read the machine's definition, so an arm added later that
//! ends an identity, clears the mob, seats a member, reads the wake gate,
//! sets a member Waking, takes a mob out of Running, sets either fact,
//! authorizes a member for the explicit resume, records resume work, replays
//! a seat row, replays a record of the facts or of the kept mob, or enters
//! the Destroyed phase cannot leave the facts behind unseen. The others drive
//! the schema crate's own instantiation of the machine through its replay
//! signals.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AgentIdentity, AgentRuntimeId, FenceToken, Generation, IdentityEntryOrigin,
    MemberMaterializationPhase, MobMachineAuthority, MobMachineEffect, MobMachineInput,
    MobMachineMutator, MobMachineSignal, PlacedCompletionLifecycleIntentKind, SessionId,
    SpawnPolicyRuntimeMode,
};
use meerkat_machine_schema::{
    Expr, MachineSchema, TransitionSchema, Update, canonical_machine_schemas,
};

type Authority = MobMachineAuthority;
type Signal = MobMachineSignal;

const MARK: &str = "member_operation_owner_ended";
const RELEASE: &str = "member_released_from_owner";

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

fn mob_machine() -> MachineSchema {
    canonical_machine_schemas()
        .into_iter()
        .find(|machine| machine.machine.as_str() == "MobMachine")
        .expect("the catalog holds MobMachine")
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

fn names(field: &impl std::fmt::Debug, name: &str) -> bool {
    format!("{field:?}") == format!("FieldId(\"{name}\")")
}

/// Whether `value`, printed, holds the quoted name `name`.
fn holds_name(value: &impl std::fmt::Debug, name: &str) -> bool {
    format!("{value:?}").contains(&format!("\"{name}\""))
}

/// The quoted names in `value`, printed.
fn quoted_names(value: &impl std::fmt::Debug) -> Vec<String> {
    format!("{value:?}")
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// Whether the arm writes `field` in any way.
fn writes(arm: &TransitionSchema, name: &str) -> bool {
    flattened(&arm.updates)
        .into_iter()
        .any(|update| match update {
            Update::Assign { field, .. }
            | Update::MapInsert { field, .. }
            | Update::MapIncrement { field, .. }
            | Update::MapDecrement { field, .. }
            | Update::MapRemove { field, .. }
            | Update::SetInsert { field, .. }
            | Update::SetRemove { field, .. } => names(field, name),
            _ => false,
        })
}

/// Whether the arm ends the set `name` for its identity, or clears it.
fn ends(arm: &TransitionSchema, name: &str) -> bool {
    flattened(&arm.updates)
        .into_iter()
        .any(|update| match update {
            Update::SetRemove { field, .. } | Update::Assign { field, .. } => names(field, name),
            _ => false,
        })
}

/// Whether the arm inserts into the set `name`.
fn inserts(arm: &TransitionSchema, name: &str) -> bool {
    flattened(&arm.updates)
        .into_iter()
        .any(|update| matches!(update, Update::SetInsert { field, .. } if names(field, name)))
}

/// Whether the arm removes its identity's release, and only under the
/// condition that MobMachine's record of entries holds the identity.
fn ends_the_release_of_an_entry_only(arm: &TransitionSchema) -> bool {
    let under_the_entry_condition = flattened(&arm.updates)
        .into_iter()
        .filter(|update| {
            match update {
            Update::Conditional {
                condition,
                then_updates,
                ..
            } => {
                holds_name(condition, "identity_entry_origins")
                    && then_updates.iter().any(|update| {
                        matches!(update, Update::SetRemove { field, .. } if names(field, RELEASE))
                    })
            }
            _ => false,
        }
        })
        .count();
    let in_all = flattened(&arm.updates)
        .into_iter()
        .filter(|update| match update {
            Update::Assign { field, .. }
            | Update::SetInsert { field, .. }
            | Update::SetRemove { field, .. } => names(field, RELEASE),
            _ => false,
        })
        .count();
    under_the_entry_condition == 1 && in_all == 1
}

/// Every arm that ends an identity's life (it moves `identity_life_ends`)
/// and every arm that clears the mob (it clears the fork lineage, which
/// lives as long as an identity does) ends both facts. The arms are named,
/// so a new one shows up here.
#[test]
fn every_arm_that_ends_an_identity_and_every_clear_of_the_mob_ends_both_facts() {
    let machine = mob_machine();
    let ending: Vec<&TransitionSchema> = machine
        .transitions
        .iter()
        .filter(|arm| {
            writes(arm, "identity_life_ends")
                || flattened(&arm.updates).into_iter().any(|update| {
                    matches!(update, Update::Assign { field, .. } if names(field, "member_instruction_lineage"))
                })
        })
        .collect();
    let mut named: Vec<&str> = ending.iter().map(|arm| arm.name.as_str()).collect();
    named.sort_unstable();
    println!(
        "ARMS THAT END AN IDENTITY OR CLEAR THE MOB | {}",
        named.join(", ")
    );
    assert_eq!(
        named,
        [
            "DestroyFromAny",
            "DestroyMob",
            "EndIdentityLifeCompleted",
            "EndIdentityLifeDestroyed",
            "EndIdentityLifeRunning",
            "EndIdentityLifeStopped",
            "ObserveRespawnTopologyAbandonedTerminalFresh",
            "ObserveRespawnTopologyAbandonedTerminalRecoveredFresh",
            "RemoveIdentityEntryRemoved",
            "ResetToRunning",
            "UnlistIdentityEntryRemoved",
        ],
        "the arms that end an identity or clear the mob"
    );
    for arm in ending {
        assert!(
            ends(arm, MARK) && ends(arm, RELEASE),
            "{} ends an identity or clears the mob and leaves an operation owner fact",
            arm.name.as_str()
        );
    }
}

/// What a seat does to the two facts. The arms that seat a member are the
/// arms that insert into `identity_to_runtime`, so a new one shows up here.
/// No seat writes the mark: a mark ends by its host's release, by the
/// unmark of an end that was not applied, with the identity's life or with
/// a clear of the mob, never by a seat. The four live seats (a spawn's
/// membership commit in its three forms and a dormant seat) end the release
/// for a name MobMachine holds an entry for, whose seat writes a new seat
/// record; so does the replay of a seat row. The rotation arms, which carry
/// their seat record, and the three replay seats write neither. Only the
/// mark's, the release's and their replays' arms insert.
#[test]
fn a_seat_never_ends_the_mark_and_a_seat_of_an_entrys_member_ends_the_release() {
    const LIVE_SEATS: [&str; 4] = [
        "CommitDormantSeatRunning",
        "CommitSpawnMembershipFresh",
        "CommitSpawnMembershipFreshPeerOnly",
        "CommitSpawnMembershipRemote",
    ];
    const REPLAY_SEATS: [&str; 3] = [
        "RecoverCommittedPlacedSpawnRunning",
        "RecoverRosterMemberResetRunning",
        "RecoverRosterMemberRunning",
    ];
    const ROTATIONS: [&str; 6] = [
        "CommitMemberRotationLive",
        "CommitMemberRotationLiveKickoff",
        "CommitMemberRotationRetired",
        "CommitMemberRotationRetiredKickoff",
        "CommitMemberRotationSameSession",
        "CommitMemberRotationSameSessionKickoff",
    ];
    let machine = mob_machine();
    let seats: Vec<&TransitionSchema> = machine
        .transitions
        .iter()
        .filter(|arm| {
            flattened(&arm.updates).into_iter().any(|update| {
                matches!(update, Update::MapInsert { field, .. } if names(field, "identity_to_runtime"))
            })
        })
        .collect();
    let mut live = Vec::new();
    let mut replayed = Vec::new();
    let mut rotations = std::collections::BTreeSet::new();
    for arm in &seats {
        let name = arm.name.as_str();
        let rotation = name
            .strip_suffix("Running")
            .or_else(|| name.strip_suffix("Stopped"))
            .filter(|base| ROTATIONS.contains(base));
        assert!(
            !writes(arm, MARK),
            "{name} seats a member and writes the mark"
        );
        if LIVE_SEATS.contains(&name) {
            live.push(name);
            assert!(
                ends_the_release_of_an_entry_only(arm),
                "{name} seats a member and does not end the release of an entry's member, or \
                 writes the release otherwise"
            );
        } else if REPLAY_SEATS.contains(&name) {
            replayed.push(name);
            assert!(
                !writes(arm, RELEASE),
                "{name} replays a seat and writes the release"
            );
        } else if let Some(base) = rotation {
            rotations.insert(base);
            assert!(
                !writes(arm, RELEASE),
                "{name} is a rotation's arm and writes the release"
            );
        } else {
            panic!("{name} seats a member and is not known to this row");
        }
    }
    live.sort_unstable();
    replayed.sort_unstable();
    println!(
        "ARMS THAT SEAT A MEMBER | {} | live {} | replay {} | rotation {}",
        seats.len(),
        live.join(", "),
        replayed.join(", "),
        rotations.iter().copied().collect::<Vec<_>>().join(", ")
    );
    assert_eq!(live, LIVE_SEATS, "the live seats");
    assert_eq!(replayed, REPLAY_SEATS, "the replay seats");
    assert_eq!(
        rotations.into_iter().collect::<Vec<_>>(),
        ROTATIONS,
        "the rotation arms"
    );

    let seat_row = machine
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "RecoverMemberSeatBeganRunning")
        .expect("the replay arm of a seat row");
    assert!(
        !writes(seat_row, MARK) && ends_the_release_of_an_entry_only(seat_row),
        "the replay of a seat row keeps the mark and ends the release of an entry's member only"
    );

    let mut inserting: Vec<&str> = machine
        .transitions
        .iter()
        .filter(|arm| inserts(arm, MARK) || inserts(arm, RELEASE))
        .map(|arm| arm.name.as_str())
        .collect();
    inserting.sort_unstable();
    assert_eq!(
        inserting,
        [
            "MarkMemberOperationOwnerEndedCompleted",
            "MarkMemberOperationOwnerEndedRunning",
            "MarkMemberOperationOwnerEndedStopped",
            "RecoverMemberOperationOwnerEndedCompleted",
            "RecoverMemberOperationOwnerEndedRunning",
            "RecoverMemberReleasedFromOperationOwnerCompleted",
            "RecoverMemberReleasedFromOperationOwnerRunning",
            "ReleaseMemberOperationOwnerRecorded",
            "ReleaseMemberOperationOwnerRecordedCompleted",
            "ReleaseMemberOperationOwnerRecordedStopped",
        ],
        "the arms that set a fact"
    );
}

/// The wake refusal kind holds the eleven values it was released with, and
/// the helper that answers it names no other. The mark of an ended
/// operation owner is not one of them.
#[test]
fn the_wake_refusal_kind_holds_its_released_values() {
    const RELEASED: [&str; 11] = [
        "Broken",
        "Retiring",
        "NotAMember",
        "HostOwned",
        "MobNotRunning",
        "LifecycleOriginFenced",
        "NonAuthoritativeComposition",
        "HostPreparationPending",
        "ResumeGateUnavailable",
        "SuppressedLifecycleNotice",
        "SenderWaking",
    ];
    let machine = mob_machine();
    let kind = machine
        .named_types
        .iter()
        .find(|binding| holds_name(&binding.name, "MemberWakeRefusalKind"))
        .expect("the wake refusal kind");
    let values = quoted_names(&kind.rust);
    println!(
        "WAKE REFUSAL KIND | {} values | {}",
        values.len(),
        values.join(", ")
    );
    assert_eq!(values, RELEASED, "the released values, in their order");
    let helper = machine
        .helpers
        .iter()
        .find(|helper| helper.name == "member_wake_refusal")
        .expect("the wake gate's helper");
    assert_eq!(
        helper.params.len(),
        13,
        "the helper reads the thirteen facts it was released with"
    );
    assert!(
        !holds_name(&helper.body, "OperationOwnerEnded"),
        "the helper answers no kind for the mark"
    );
}

/// Every arm that reads the wake gate (`member_wake_refusal`) in a guard
/// also asks the one helper that answers whether the member may be woken
/// (`member_may_be_woken`: no released refusal, and not marked without a
/// release unless it is live and was not observed missing), so no reader of
/// the gate misses the mark. The one exception is the arm that refuses a
/// wake for a released refusal, which answers that refusal's kind. The arm
/// that refuses for the mark emits its own effect and no wake verdict, and
/// no wake verdict of any arm carries a kind for the mark.
#[test]
fn every_arm_that_reads_the_wake_gate_asks_whether_the_member_may_be_woken() {
    let machine = mob_machine();
    let reads = |arm: &TransitionSchema, helper: &str| {
        arm.guards
            .iter()
            .any(|guard| holds_name(&guard.expr, helper))
    };
    let mut readers: Vec<(&str, bool)> = machine
        .transitions
        .iter()
        .filter(|arm| reads(arm, "member_wake_refusal"))
        .map(|arm| (arm.name.as_str(), reads(arm, "member_may_be_woken")))
        .collect();
    readers.sort_unstable();
    println!(
        "READERS OF THE WAKE GATE | {}",
        readers
            .iter()
            .map(|(name, asks)| format!("{name} asks={asks}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(
        readers,
        [
            ("WakeMemberAlreadyLiveRunning", true),
            ("WakeMemberAuthorizedRunning", true),
            ("WakeMemberJoinedRunning", true),
            ("WakeMemberOperationOwnerEndedRunning", true),
            ("WakeMemberRefusedRunning", false),
            ("WireMembersPlacedPeerWakeFirstEnd", true),
            ("WireMembersPlacedPeerWakeSecondEnd", true),
            ("WireMembersRunning", true),
            ("WireMembersWithTrustPlacedPeerWakeFirstEnd", true),
            ("WireMembersWithTrustPlacedPeerWakeSecondEnd", true),
            ("WireMembersWithTrustRunning", true),
        ],
        "the arms that read the wake gate, and whether each asks the one helper"
    );

    let emits = |arm: &TransitionSchema, effect: &str| {
        arm.emit
            .iter()
            .filter(|emit| holds_name(&emit.variant, effect))
            .count()
    };
    for arm in &machine.transitions {
        for emit in &arm.emit {
            if holds_name(&emit.variant, "MemberWakeClassified") {
                assert!(
                    !holds_name(&emit.fields, "OperationOwnerEnded"),
                    "{} takes a wake verdict that names the mark",
                    arm.name.as_str()
                );
            }
        }
    }
    let mut own: Vec<&str> = machine
        .transitions
        .iter()
        .filter(|arm| emits(arm, "MemberWakeRefusedOperationOwnerEnded") > 0)
        .map(|arm| arm.name.as_str())
        .collect();
    own.sort_unstable();
    assert_eq!(
        own,
        ["WakeMemberOperationOwnerEndedRunning"],
        "the arm that refuses a wake for the mark"
    );
    let twin = machine
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "WakeMemberOperationOwnerEndedRunning")
        .expect("the arm that refuses a wake for the mark");
    assert_eq!(
        (twin.emit.len(), emits(twin, "MemberWakeClassified")),
        (1, 0),
        "it emits its own effect and takes no wake verdict"
    );
    assert!(twin.updates.is_empty(), "and changes nothing");
}

/// The member `expr` requires `set` not to hold, when `expr` is exactly that
/// requirement.
fn member_required_absent_from<'a>(expr: &'a Expr, set: &str) -> Option<&'a Expr> {
    fn tested<'a>(inner: &'a Expr, set: &str) -> Option<&'a Expr> {
        match inner {
            Expr::Contains { collection, value } if holds_name(collection, set) => {
                Some(value.as_ref())
            }
            _ => None,
        }
    }
    match expr {
        Expr::Eq(left, right) if **right == Expr::Bool(false) => tested(left, set),
        Expr::Not(inner) => tested(inner, set),
        _ => None,
    }
}

/// How an arm's guards ask about the mark before the arm acts on a member:
/// through the helper that answers whether the member may be woken, through
/// the boot verdict's helper (whose owner-ended argument keeps a marked
/// member Dormant), by requiring that the member is not marked, by requiring
/// that it is, or not at all.
fn asks_about_the_mark(arm: &TransitionSchema) -> &'static str {
    // A guard that calls `helper` with the mark among its arguments and does
    // not compare the answer with `false` (the arm that refuses a wake for
    // the mark does that).
    let admits_through = |helper: &str| {
        arm.guards.iter().any(|guard| {
            let printed = format!("{:?}", guard.expr);
            printed.contains(&format!("helper: \"{helper}\""))
                && holds_name(&guard.expr, MARK)
                && !printed.ends_with("Bool(false))")
        })
    };
    let requires_marked = arm.guards.iter().any(|guard| {
        matches!(
            &guard.expr,
            Expr::Eq(left, right)
                if **right == Expr::Bool(true)
                    && matches!(
                        left.as_ref(),
                        Expr::Contains { collection, .. } if holds_name(collection, MARK)
                    )
        )
    });
    if admits_through("member_may_be_woken") {
        "member_may_be_woken"
    } else if admits_through("member_boot_materialization") {
        "member_boot_materialization"
    } else if arm
        .guards
        .iter()
        .any(|guard| member_required_absent_from(&guard.expr, MARK).is_some())
    {
        "not marked"
    } else if requires_marked {
        "marked"
    } else {
        "nothing"
    }
}

/// Every arm that moves a member's residency phase to Waking (it opens a
/// wake attempt over the member) asks about the mark in a guard: through the
/// helper that answers whether the member may be woken, through the boot
/// verdict's helper, or by requiring that the member is not marked. The
/// arms are derived from the update that writes the phase, so an arm added
/// later that wakes a member shows up here.
#[test]
fn every_arm_that_sets_a_member_waking_asks_about_the_mark() {
    let machine = mob_machine();
    let mut waking: Vec<(&str, &str)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            flattened(&arm.updates).into_iter().any(|update| {
                matches!(
                    update,
                    Update::MapInsert { field, value, .. }
                        if names(field, "member_materialization") && holds_name(value, "Waking")
                )
            })
        })
        .map(|arm| (arm.name.as_str(), asks_about_the_mark(arm)))
        .collect();
    waking.sort_unstable();
    println!(
        "ARMS THAT SET A MEMBER WAKING | {} | {}",
        waking.len(),
        waking
            .iter()
            .map(|(name, asks)| format!("{name} asks={asks}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(
        waking,
        [
            ("AuthorizeExplicitResumeMemberLiveRunning", "not marked"),
            ("AuthorizeExplicitResumeMemberRunning", "not marked"),
            ("ClassifyMemberLiveMaterializationRevivable", "not marked"),
            ("PlanBootMaterializationWake", "member_boot_materialization"),
            ("WakeMemberAuthorizedRunning", "member_may_be_woken"),
            ("WireMembersPlacedPeerWakeFirstEnd", "member_may_be_woken"),
            ("WireMembersPlacedPeerWakeSecondEnd", "member_may_be_woken"),
            (
                "WireMembersWithTrustPlacedPeerWakeFirstEnd",
                "member_may_be_woken"
            ),
            (
                "WireMembersWithTrustPlacedPeerWakeSecondEnd",
                "member_may_be_woken"
            ),
        ],
        "the arms that set a member Waking, and how each asks about the mark"
    );
}

/// "Marked" is "marked and holds no release", by the writers of the two
/// facts. Every arm that sets the mark sets it only for a member that holds
/// no release: by a guard on that (the live input's arm, in each phase it is
/// taken in) or under that condition (the replay of the record). Every arm
/// that sets the release removes the mark of the same member in the same
/// step, unconditionally. No arm sets both. So a member never holds both,
/// and an arm that asks whether a member is marked asks whether it is marked
/// and not released.
#[test]
fn a_mark_is_set_only_without_a_release_and_a_release_removes_the_mark() {
    let machine = mob_machine();
    let sets = |update: &Update, name: &str| -> bool {
        matches!(update, Update::SetInsert { field, .. } if names(field, name))
    };
    let mut marking = Vec::new();
    let mut releasing = Vec::new();
    for arm in &machine.transitions {
        let name = arm.name.as_str();
        let all = flattened(&arm.updates);
        let marks: Vec<&Expr> = all
            .iter()
            .copied()
            .filter_map(|update| match update {
                Update::SetInsert { field, value } if names(field, MARK) => Some(value),
                _ => None,
            })
            .collect();
        let releases: Vec<&Expr> = all
            .iter()
            .copied()
            .filter_map(|update| match update {
                Update::SetInsert { field, value } if names(field, RELEASE) => Some(value),
                _ => None,
            })
            .collect();
        assert!(
            marks.is_empty() || releases.is_empty(),
            "{name} sets the mark and the release in one step"
        );
        if let [member] = marks.as_slice() {
            let by_guard = arm
                .guards
                .iter()
                .any(|guard| member_required_absent_from(&guard.expr, RELEASE) == Some(*member));
            let under_condition = !arm.updates.iter().any(|update| sets(update, MARK))
                && arm.updates.iter().any(|update| {
                    matches!(
                        update,
                        Update::Conditional { condition, then_updates, .. }
                            if member_required_absent_from(condition, RELEASE) == Some(*member)
                                && then_updates.iter().any(|update| sets(update, MARK))
                    )
                });
            marking.push((
                name,
                if by_guard {
                    "guard"
                } else if under_condition {
                    "condition"
                } else {
                    "neither"
                },
            ));
        } else if !marks.is_empty() {
            panic!("{name} sets the mark more than once");
        }
        if let [member] = releases.as_slice() {
            let removes_the_mark = arm.updates.iter().any(|update| {
                matches!(
                    update,
                    Update::SetRemove { field, value } if names(field, MARK) && value == *member
                )
            });
            releasing.push((name, removes_the_mark));
        } else if !releases.is_empty() {
            panic!("{name} sets the release more than once");
        }
    }
    marking.sort_unstable();
    releasing.sort_unstable();
    println!(
        "WRITERS OF THE MARK AND THE RELEASE | mark set {} | release set {}",
        marking
            .iter()
            .map(|(name, how)| format!("{name} without a release by={how}"))
            .collect::<Vec<_>>()
            .join(", "),
        releasing
            .iter()
            .map(|(name, removes)| format!("{name} removes the mark={removes}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(
        marking,
        [
            ("MarkMemberOperationOwnerEndedCompleted", "guard"),
            ("MarkMemberOperationOwnerEndedRunning", "guard"),
            ("MarkMemberOperationOwnerEndedStopped", "guard"),
            ("RecoverMemberOperationOwnerEndedCompleted", "condition"),
            ("RecoverMemberOperationOwnerEndedRunning", "condition"),
        ],
        "every arm that sets the mark sets it only for a member that holds no release"
    );
    assert_eq!(
        releasing,
        [
            ("RecoverMemberReleasedFromOperationOwnerCompleted", true),
            ("RecoverMemberReleasedFromOperationOwnerRunning", true),
            ("ReleaseMemberOperationOwnerRecorded", true),
            ("ReleaseMemberOperationOwnerRecordedCompleted", true),
            ("ReleaseMemberOperationOwnerRecordedStopped", true),
        ],
        "every arm that sets the release removes the mark of the same member"
    );
}

/// The arms of the explicit resume's member authorization, the residency
/// phases each takes and what each requires of the mark. The three arms
/// that record resume work (two open a wake attempt over a Dormant or a
/// Live member, one joins the open attempt of a Waking member) require that
/// the member is not marked. Their two twins, in a running and in a stopped
/// mob, require that it is, and take a member in any residency phase: each
/// changes nothing and emits the one effect that says the member's
/// operation owner ended, so the input is taken for a marked member and
/// nothing is reserved, joined or rebuilt. The arms that answer a member
/// whose host preparation is owed ask nothing of the mark (they are
/// answered first: the twins require the preparation settled).
#[test]
fn the_explicit_resume_answers_a_marked_member_by_an_effect_of_its_own() {
    const OWN_EFFECT: &str = "ExplicitResumeMemberOperationOwnerEnded";
    let machine = mob_machine();
    let emits = |arm: &TransitionSchema, effect: &str| {
        arm.emit
            .iter()
            .filter(|emit| holds_name(&emit.variant, effect))
            .count()
    };
    let mut arms: Vec<(&str, String, String, &str, usize)> = machine
        .transitions
        .iter()
        .filter(|arm| arm.on.variant_str() == "AuthorizeExplicitResumeMember")
        .map(|arm| {
            (
                arm.name.as_str(),
                quoted_names(&arm.from).join("+"),
                residency_phases_asked(arm),
                asks_about_the_mark(arm),
                emits(arm, OWN_EFFECT),
            )
        })
        .collect();
    arms.sort_unstable();
    println!(
        "ARMS OF THE EXPLICIT RESUME'S MEMBER AUTHORIZATION | {}",
        arms.iter()
            .map(|(name, from, phases, asks, own)| format!(
                "{name} from={from} phase={phases} asks={asks} own={own}"
            ))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let expected =
        |name: &'static str, from: &str, phases: &str, asks: &'static str, own: usize| {
            (name, from.to_string(), phases.to_string(), asks, own)
        };
    assert_eq!(
        arms,
        [
            expected(
                "AuthorizeExplicitResumeMemberHeldRunning",
                "Running",
                "any",
                "nothing",
                0
            ),
            expected(
                "AuthorizeExplicitResumeMemberHeldStopped",
                "Stopped",
                "any",
                "nothing",
                0
            ),
            expected(
                "AuthorizeExplicitResumeMemberJoinRunning",
                "Running",
                "Waking",
                "not marked",
                0
            ),
            expected(
                "AuthorizeExplicitResumeMemberLiveRunning",
                "Running",
                "Live",
                "not marked",
                0
            ),
            expected(
                "AuthorizeExplicitResumeMemberOperationOwnerEndedRunning",
                "Running",
                "Dormant+Waking+Live",
                "marked",
                1
            ),
            expected(
                "AuthorizeExplicitResumeMemberOperationOwnerEndedStopped",
                "Stopped",
                "Dormant+Waking+Live",
                "marked",
                1
            ),
            expected(
                "AuthorizeExplicitResumeMemberRunning",
                "Running",
                "Dormant",
                "not marked",
                0
            ),
        ],
        "the arms of the member authorization, the phases each takes and what each requires of \
         the mark"
    );
    let mut own: Vec<&str> = machine
        .transitions
        .iter()
        .filter(|arm| emits(arm, OWN_EFFECT) > 0)
        .map(|arm| arm.name.as_str())
        .collect();
    own.sort_unstable();
    assert_eq!(
        own,
        [
            "AuthorizeExplicitResumeMemberOperationOwnerEndedRunning",
            "AuthorizeExplicitResumeMemberOperationOwnerEndedStopped",
        ],
        "only the two twins emit the effect"
    );
    for arm in machine
        .transitions
        .iter()
        .filter(|arm| emits(arm, OWN_EFFECT) > 0)
    {
        let name = arm.name.as_str();
        assert!(
            arm.updates.is_empty() && arm.emit.len() == 1,
            "{name} changes nothing and emits its one effect"
        );
        let guard = |named: &str| arm.guards.iter().any(|guard| guard.name == named);
        assert!(
            guard("host_preparation_settled"),
            "{name} answers after the arm for a member whose host preparation is owed"
        );
        assert_eq!(
            residency_phases_asked(arm),
            "Dormant+Waking+Live",
            "{name} answers a member in any residency phase: a member marked while Waking too"
        );
    }
}

/// The residency phases an arm's guards name for its member, in the order
/// Dormant, Waking, Live, or "any" when no guard of the arm reads the
/// member's residency phase.
fn residency_phases_asked(arm: &TransitionSchema) -> String {
    let named: Vec<&str> = ["Dormant", "Waking", "Live"]
        .into_iter()
        .filter(|phase| {
            arm.guards.iter().any(|guard| {
                holds_name(&guard.expr, "member_materialization") && holds_name(&guard.expr, phase)
            })
        })
        .collect();
    if named.is_empty() {
        "any".to_string()
    } else {
        named.join("+")
    }
}

/// Every arm that records resume work for a member (an insert into
/// `explicit_resume_member_work`) asks about the mark, so the explicit
/// resume takes over no member marked as one whose operation owner ended:
/// not a Dormant or a Live one it would reserve, and not one that is Waking
/// under an attempt opened before it was marked, which it would join. The
/// arms are derived from the update that records the work, so an arm added
/// later that records it shows up here.
#[test]
fn every_arm_that_records_resume_work_asks_about_the_mark() {
    let machine = mob_machine();
    let mut recording: Vec<(&str, String, &str)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            flattened(&arm.updates).into_iter().any(|update| {
                matches!(
                    update,
                    Update::MapInsert { field, .. } if names(field, "explicit_resume_member_work")
                )
            })
        })
        .map(|arm| {
            (
                arm.name.as_str(),
                residency_phases_asked(arm),
                asks_about_the_mark(arm),
            )
        })
        .collect();
    recording.sort_unstable();
    println!(
        "ARMS THAT RECORD RESUME WORK | {} | {}",
        recording.len(),
        recording
            .iter()
            .map(|(name, phases, asks)| format!("{name} phase={phases} asks={asks}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(
        recording,
        [
            (
                "AuthorizeExplicitResumeMemberJoinRunning",
                "Waking".to_string(),
                "not marked"
            ),
            (
                "AuthorizeExplicitResumeMemberLiveRunning",
                "Live".to_string(),
                "not marked"
            ),
            (
                "AuthorizeExplicitResumeMemberRunning",
                "Dormant".to_string(),
                "not marked"
            ),
        ],
        "the arms that record resume work, the phase each takes and how each asks about the mark"
    );
}

/// No member is Waking in a mob that is not Running, by the arms. Every arm
/// that sets a member Waking is taken in a running mob and leaves it
/// running. Every arm that takes a mob out of Running closes every open
/// wake attempt in its own step (each member with one returns to Dormant
/// and the attempts are cleared) or clears every residency phase. So the
/// explicit resume's member authorization meets no Waking member while the
/// mob is still Stopped.
#[test]
fn no_arm_leaves_a_member_waking_in_a_mob_that_is_not_running() {
    let machine = mob_machine();
    let sets_waking = |arm: &TransitionSchema| {
        flattened(&arm.updates).into_iter().any(|update| {
            matches!(
                update,
                Update::MapInsert { field, value, .. }
                    if names(field, "member_materialization") && holds_name(value, "Waking")
            )
        })
    };
    let mut waking: Vec<(&str, String, String)> = machine
        .transitions
        .iter()
        .filter(|arm| sets_waking(arm))
        .map(|arm| {
            (
                arm.name.as_str(),
                quoted_names(&arm.from).join("+"),
                quoted_names(&arm.to).join("+"),
            )
        })
        .collect();
    waking.sort_unstable();
    let clears = |arm: &TransitionSchema, name: &str| {
        arm.updates
            .iter()
            .any(|update| matches!(update, Update::Assign { field, .. } if names(field, name)))
    };
    let returns_every_waking_member_to_dormant = |arm: &TransitionSchema| {
        arm.updates.iter().any(|update| {
            matches!(
                update,
                Update::ForEach { over, updates, .. }
                    if holds_name(over, "member_wake_attempts")
                        && updates.iter().any(|update| matches!(
                            update,
                            Update::MapInsert { field, value, .. }
                                if names(field, "member_materialization")
                                    && holds_name(value, "Dormant")
                        ))
            )
        }) && clears(arm, "member_wake_attempts")
    };
    let mut leaving: Vec<(&str, String, &str)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            quoted_names(&arm.from)
                .iter()
                .any(|phase| phase == "Running")
                && quoted_names(&arm.to).iter().all(|phase| phase != "Running")
        })
        .map(|arm| {
            (
                arm.name.as_str(),
                quoted_names(&arm.to).join("+"),
                if returns_every_waking_member_to_dormant(arm) {
                    "closes every attempt"
                } else if clears(arm, "member_materialization") {
                    "clears every phase"
                } else {
                    "leaves a Waking member"
                },
            )
        })
        .collect();
    leaving.sort_unstable();
    println!(
        "WAKING OUTSIDE A RUNNING MOB | arms that set a member Waking {} | arms that leave \
         Running {}",
        waking
            .iter()
            .map(|(name, from, to)| format!("{name} from={from} to={to}"))
            .collect::<Vec<_>>()
            .join(", "),
        leaving
            .iter()
            .map(|(name, to, how)| format!("{name} to={to} {how}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(waking.len(), 9, "the arms that set a member Waking");
    for (name, from, to) in &waking {
        assert_eq!(
            (from.as_str(), to.as_str()),
            ("Running", "Running"),
            "{name} sets a member Waking outside a running mob"
        );
    }
    assert!(!leaving.is_empty(), "some arm takes a mob out of Running");
    for (name, _, how) in &leaving {
        assert_ne!(
            *how, "leaves a Waking member",
            "{name} takes the mob out of Running and leaves a member Waking"
        );
    }
}

/// The replay of a seat row is taken in every phase a fold replays the
/// records of the two facts in: a fold that applies a completion at its row
/// meets the rows journaled after it in a Completed machine, the seat row of
/// a committed placed member among them. In a completed mob the replay does
/// what it does in a running one: it keeps a mark and ends the release of
/// the seat before it for a name MobMachine holds an entry for.
#[test]
fn the_replay_of_a_seat_row_is_taken_wherever_the_records_replay() {
    let machine = mob_machine();
    let phases_of = |signal: &str| {
        let mut phases: Vec<String> = machine
            .transitions
            .iter()
            .filter(|arm| arm.on.variant_str() == signal)
            .flat_map(|arm| quoted_names(&arm.from))
            .collect();
        phases.sort_unstable();
        phases
    };
    let seat = phases_of("RecoverMemberSeatBegan");
    let records = [
        "RecoverMemberOperationOwnerEnded",
        "RecoverMemberReleasedFromOperationOwner",
        "RecoverMemberOperationOwnerEndNotApplied",
    ]
    .map(phases_of);

    let mut authority = Authority::new();
    for name in ["entry-marked", "entry-released"] {
        let (member, runtime) = recovered_member(&mut authority, name);
        replay(
            &mut authority,
            Signal::RecoverIdentityEntry {
                agent_identity: member,
                agent_runtime_id: runtime,
                origin: IdentityEntryOrigin::Declared,
            },
        );
    }
    replay(
        &mut authority,
        Signal::RecoverMemberOperationOwnerEnded {
            agent_identity: identity("entry-marked"),
        },
    );
    replay(
        &mut authority,
        Signal::RecoverMemberReleasedFromOperationOwner {
            agent_identity: identity("entry-released"),
        },
    );
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
            intent: PlacedCompletionLifecycleIntentKind::Complete,
        },
    )
    .expect("the completion's quiesce begins");
    MobMachineMutator::apply(&mut authority, MobMachineInput::Complete).expect("the mob completes");
    let taken: Vec<bool> = ["entry-marked", "entry-released"]
        .into_iter()
        .map(|name| {
            authority
                .apply_signal(Signal::RecoverMemberSeatBegan {
                    agent_identity: identity(name),
                })
                .is_ok()
        })
        .collect();
    println!(
        "REPLAY OF SEAT ROWS IN A COMPLETED MOB | phases of the seat row's replay {seat:?} | \
         phases of the records' replays {records:?} | taken {taken:?} | an entry's member \
         marked={} | an entry's member released={}",
        marked(&authority, "entry-marked"),
        released(&authority, "entry-released")
    );
    for phases in &records {
        assert_eq!(
            &seat, phases,
            "the seat row's replay is taken in the phases a record's replay is taken in"
        );
    }
    assert_eq!(
        seat,
        ["Completed", "Running"],
        "the phases a fold replays in"
    );
    assert_eq!(taken, [true, true], "a completed mob takes the replay");
    assert!(
        marked(&authority, "entry-marked"),
        "a seat never ends a mark"
    );
    assert!(
        !released(&authority, "entry-released"),
        "a new seat record of an entry's member holds no release of the seat before it"
    );
    for arm in machine
        .transitions
        .iter()
        .filter(|arm| arm.on.variant_str() == "RecoverMemberSeatBegan")
    {
        assert!(
            !writes(arm, MARK) && ends_the_release_of_an_entry_only(arm),
            "{} keeps the mark and ends the release of an entry's member only",
            arm.name.as_str()
        );
    }
}

/// The replay arms of the two facts' records, of a seat's beginning and of
/// the kept mob are replay only: each carries the guard `replay_not_sealed`
/// as its first guard, in the form the machine's other replay arms carry it,
/// so its signal is taken only while the member plan is not sealed. The
/// three twins that recover the session binding of a marked member do not
/// carry it: their signal is also sent on a running mob after the seal, as
/// the signal of the three arms they are the twins of. The replay arms are
/// derived from their signals and the twins from their guard, so an arm
/// added later for one of them shows up here.
#[test]
fn the_replay_arms_of_the_owner_records_are_taken_only_before_the_seal() {
    const NOT_SEALED: &str = "replay_not_sealed";
    let machine = mob_machine();
    let form = machine
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == "RecoverMemberSeatSessionBornRunning")
        .and_then(|arm| arm.guards.iter().find(|guard| guard.name == NOT_SEALED))
        .map(|guard| format!("{:?}", guard.expr))
        .expect("the replay of a seat's session state carries the guard");
    let named = |arm: &TransitionSchema| arm.guards.iter().any(|guard| guard.name == NOT_SEALED);
    let first_and_in_form = |arm: &TransitionSchema| {
        arm.guards
            .first()
            .is_some_and(|guard| guard.name == NOT_SEALED && format!("{:?}", guard.expr) == form)
    };
    let replay_signals = [
        "RecoverMemberOperationOwnerEnded",
        "RecoverMemberReleasedFromOperationOwner",
        "RecoverMemberOperationOwnerEndNotApplied",
        "RecoverMemberSeatBegan",
        "RecoverOwnerArchiveCleanupCleared",
    ];
    let mut replay_arms: Vec<(&str, bool)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            replay_signals
                .iter()
                .any(|signal| arm.on.variant_str() == *signal)
        })
        .map(|arm| (arm.name.as_str(), first_and_in_form(arm)))
        .collect();
    replay_arms.sort_unstable();
    let mut binding_twins: Vec<(&str, bool)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            arm.on.variant_str() == "RecoverMemberSessionBinding"
                && arm
                    .guards
                    .iter()
                    .any(|guard| guard.name == "operation_owner_ended")
        })
        .map(|arm| (arm.name.as_str(), named(arm)))
        .collect();
    binding_twins.sort_unstable();
    println!(
        "REPLAY ARMS AND THE SEAL | the guard's form {form} | replay arms, first guard is the \
         guard: {replay_arms:?} | binding twins, carry the guard: {binding_twins:?}"
    );
    assert_eq!(
        replay_arms,
        [
            ("RecoverMemberOperationOwnerEndNotAppliedCompleted", true),
            ("RecoverMemberOperationOwnerEndNotAppliedRunning", true),
            ("RecoverMemberOperationOwnerEndedCompleted", true),
            ("RecoverMemberOperationOwnerEndedRunning", true),
            ("RecoverMemberReleasedFromOperationOwnerCompleted", true),
            ("RecoverMemberReleasedFromOperationOwnerRunning", true),
            ("RecoverMemberSeatBeganCompleted", true),
            ("RecoverMemberSeatBeganRunning", true),
            ("RecoverOwnerArchiveCleanupClearedRunning", true),
        ],
        "every replay arm of the records is taken only while the member plan is not sealed"
    );
    assert_eq!(
        binding_twins,
        [
            (
                "RecoverMemberSessionBindingAlreadyCurrentOwnerEndedRunning",
                false
            ),
            ("RecoverMemberSessionBindingFreshOwnerEndedRunning", false),
            (
                "RecoverMemberSessionBindingReplacingOwnerEndedRunning",
                false
            ),
        ],
        "the binding recovery of a marked member is taken after the seal too"
    );
}

/// No member is seated in a destroyed mob, so the three operation owner
/// inputs have no arm there: every arm that moves a mob into Destroyed from
/// another phase clears the roster and both facts, and no arm taken in
/// Destroyed seats a member or sets a fact.
#[test]
fn a_destroyed_mob_seats_nobody_and_holds_neither_fact() {
    let machine = mob_machine();
    let destroyed = |phase: &dyn std::fmt::Debug| format!("{phase:?}").contains("\"Destroyed\"");
    let mut entering = Vec::new();
    for arm in &machine.transitions {
        let from_destroyed = arm.from.iter().any(|phase| destroyed(phase));
        if destroyed(&arm.to) && arm.from.iter().any(|phase| !destroyed(phase)) {
            entering.push(arm.name.as_str());
            let clears = |name: &str| {
                flattened(&arm.updates).into_iter().any(
                    |update| matches!(update, Update::Assign { field, .. } if names(field, name)),
                )
            };
            assert!(
                clears("identity_to_runtime") && clears(MARK) && clears(RELEASE),
                "{} enters Destroyed and leaves a member or a fact",
                arm.name.as_str()
            );
        }
        if from_destroyed {
            let seats = flattened(&arm.updates).into_iter().any(|update| {
                matches!(update, Update::MapInsert { field, .. } if names(field, "identity_to_runtime"))
            });
            assert!(
                !seats && !inserts(arm, MARK) && !inserts(arm, RELEASE),
                "{} is taken in Destroyed and seats a member or sets a fact",
                arm.name.as_str()
            );
        }
    }
    entering.sort_unstable();
    println!("ARMS THAT ENTER DESTROYED | {}", entering.join(", "));
    assert!(
        !entering.is_empty(),
        "some arm enters Destroyed from another phase"
    );
}

fn marked(authority: &Authority, name: &str) -> bool {
    authority
        .state()
        .member_operation_owner_ended
        .contains(&identity(name))
}

fn released(authority: &Authority, name: &str) -> bool {
    authority
        .state()
        .member_released_from_owner
        .contains(&identity(name))
}

fn replay(authority: &mut Authority, signal: Signal) {
    authority
        .apply_signal(signal)
        .expect("the replay signal resolves to exactly one arm");
}

fn recovered_member(authority: &mut Authority, name: &str) -> (AgentIdentity, AgentRuntimeId) {
    let runtime = AgentRuntimeId::from(format!("{name}:0").as_str());
    replay(
        authority,
        Signal::RecoverRosterMember {
            agent_identity: identity(name),
            agent_runtime_id: runtime.clone(),
            fence_token: FenceToken(7),
            generation: Generation(0),
            profile_name: "worker".to_string(),
            runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
            external_addressable: true,
        },
    );
    (identity(name), runtime)
}

/// The replay of a seat row keeps a mark and ends the release of the seat
/// before it when MobMachine's own record of entries holds the name, the
/// condition the live seat arms read; for a member no entry holds (a
/// respawn's successor) it keeps the release too. The end of the identity
/// removes the mark, for that identity only.
#[test]
fn the_replay_of_a_seat_row_keeps_the_mark_and_ends_an_entrys_release() {
    let mut authority = Authority::new();
    for name in ["entry-marked", "entry-released"] {
        let (member, runtime) = recovered_member(&mut authority, name);
        replay(
            &mut authority,
            Signal::RecoverIdentityEntry {
                agent_identity: member,
                agent_runtime_id: runtime,
                origin: IdentityEntryOrigin::Declared,
            },
        );
    }
    recovered_member(&mut authority, "respawned");
    for name in ["entry-marked", "ended"] {
        replay(
            &mut authority,
            Signal::RecoverMemberOperationOwnerEnded {
                agent_identity: identity(name),
            },
        );
    }
    for name in ["entry-released", "respawned"] {
        replay(
            &mut authority,
            Signal::RecoverMemberReleasedFromOperationOwner {
                agent_identity: identity(name),
            },
        );
    }
    for name in ["entry-marked", "entry-released", "respawned"] {
        replay(
            &mut authority,
            Signal::RecoverMemberSeatBegan {
                agent_identity: identity(name),
            },
        );
    }
    replay(
        &mut authority,
        Signal::EndIdentityLife {
            agent_identity: identity("ended"),
        },
    );
    println!(
        "REPLAY OF SEAT ROWS | an entry's member marked={} | an entry's member released={} | a \
         respawned member released={} | ended marked={}",
        marked(&authority, "entry-marked"),
        released(&authority, "entry-released"),
        released(&authority, "respawned"),
        marked(&authority, "ended")
    );
    assert!(
        marked(&authority, "entry-marked"),
        "a seat never ends a mark"
    );
    assert!(
        !released(&authority, "entry-released"),
        "a new seat record of an entry's member holds no release of the seat before it"
    );
    assert!(
        released(&authority, "respawned"),
        "the seat of a member no entry holds keeps its release"
    );
    assert!(
        !marked(&authority, "ended"),
        "the end of the identity removes its mark"
    );
}

/// A name no member is seated under is not marked by the live input: the
/// fact would outlive the name's next member.
#[test]
fn a_name_no_member_is_seated_under_is_not_marked() {
    let mut authority = Authority::new();
    let before = authority.state().clone();
    let taken = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::MarkMemberOperationOwnerEnded {
            agent_identity: identity("nobody"),
        },
    )
    .expect("the input is taken");
    assert!(taken.effects().is_empty(), "nothing is emitted to journal");
    assert_eq!(authority.state(), &before, "and nothing changes");
}

/// The first recovery of a member's session binding, for a member whose
/// mark was replayed before it: the binding is installed, the member is
/// seated Dormant, and no operation owner is authorized for it: the recovery
/// says the owner ended. A member that is not marked gets its operation
/// owner authorized by the same signal.
#[test]
fn the_first_binding_of_a_marked_member_authorizes_no_operation_owner() {
    let first_binding = |authority: &mut Authority, name: &str| {
        let (member, runtime) = recovered_member(authority, name);
        let session = SessionId(format!("{name}-session"));
        let recovered = authority
            .apply_signal(Signal::RecoverMemberSessionBinding {
                agent_identity: member.clone(),
                agent_runtime_id: runtime,
                bridge_session_id: session.clone(),
                replacing: None,
            })
            .expect("the first binding recovers");
        let authorized = recovered.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SessionProvisionOperationOwnerAuthorized { .. }
            )
        });
        let ended = recovered.effects().iter().any(|effect| {
            matches!(
                effect,
                MobMachineEffect::SessionProvisionOperationOwnerEnded { agent_identity, session_id }
                    if agent_identity == &member && session_id == &session
            )
        });
        let bound = authority.state().member_session_bindings.get(&member) == Some(&session);
        let dormant = authority.state().member_materialization.get(&member)
            == Some(&MemberMaterializationPhase::Dormant);
        (authorized, ended, bound, dormant)
    };

    let mut authority = Authority::new();
    assert_eq!(
        first_binding(&mut authority, "control"),
        (true, false, true, true),
        "a member that is not marked gets its operation owner authorized"
    );

    replay(
        &mut authority,
        Signal::RecoverMemberOperationOwnerEnded {
            agent_identity: identity("survivor"),
        },
    );
    let (authorized, ended, bound, dormant) = first_binding(&mut authority, "survivor");
    println!(
        "FIRST BINDING OF A MARKED MEMBER | operation owner authorized={authorized} | said \
         ended={ended} | bound={bound} | dormant={dormant}"
    );
    assert!(
        !authorized,
        "no operation owner is authorized for a marked member's first binding"
    );
    assert!(ended, "the recovery says the operation owner ended");
    assert!(
        bound && dormant,
        "the member is seated Dormant on its session"
    );
}
