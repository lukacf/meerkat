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
//!
//! Three more rows read the definition for the two lifts of the hold (the
//! release of a member from its operation owner and the unmark of an end
//! that was not applied): each lift names the incarnation it is aimed at
//! and cannot be built without it, every arm that takes one reads that
//! incarnation, and the release verdict is as it was released.
//!
//! Three more read the definition for the explicit resume's record of a
//! marked Live member it found without a live session: the input is declared
//! last and its recording arm writes the member Dormant and leaves both
//! facts as they are, every other state takes the input and changes nothing
//! (the second arm's alternatives are the opposites of the recording arm's
//! requirements, one for one), and no arm of it asks about a member's wiring
//! or about another member's placement.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use meerkat_machine_schema::catalog::dsl::mob_machine::{
    AgentIdentity, AgentRuntimeId, FenceToken, Generation, IdentityEntryOrigin,
    MemberMaterializationPhase, MemberWakeCause, MobMachineAuthority, MobMachineEffect,
    MobMachineInput, MobMachineMutator, MobMachineSignal, PeerInputClass,
    PlacedCompletionLifecycleIntentKind, SessionId, SpawnPolicyRuntimeMode,
};
use meerkat_machine_schema::{
    Expr, MachineSchema, TransitionSchema, TypeRef, Update, canonical_machine_schemas,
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
/// answered first: the twins require the preparation settled). The effect is
/// also the answer of the two arms that record a marked Live member Dormant
/// when the resume found it without a live session; those are the arms of
/// another input and have rows of their own below.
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
            "RecordExplicitResumeMemberOperationOwnerEndedDormantRunning",
            "RecordExplicitResumeMemberOperationOwnerEndedDormantStopped",
        ],
        "only the two twins and the two arms that record such a member Dormant emit the effect"
    );
    for arm in machine.transitions.iter().filter(|arm| {
        emits(arm, OWN_EFFECT) > 0 && arm.on.variant_str() == "AuthorizeExplicitResumeMember"
    }) {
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

/// A marked member that sits on no session, from the hold to its lift, in
/// the order it can happen. The row places a member under its name with no
/// session binding (as the replay of its row leaves it, and as a member
/// spawned on no session is left under a name that kept its mark) and marks
/// it. A release aimed at it then
/// changes nothing: there is no session to record it for. The provision of
/// a session gives the member its binding and authorizes no operation
/// owner: the member is Dormant and still marked, and its wake is refused
/// as one whose operation owner ended. The release that names its
/// incarnation on that session then lifts the hold. The row does not drive
/// the spawn of a member on no session through its own inputs: that the arm
/// which places one (`CommitSpawnMembershipFreshPeerOnly`) never writes the
/// mark, and ends a recorded release only for a name MobMachine holds an
/// entry for, is judged by
/// `a_seat_never_ends_the_mark_and_a_seat_of_an_entrys_member_ends_the_release`,
/// which lists that arm.
#[test]
fn a_marked_member_on_no_session_is_released_once_a_session_is_provided_for_it() {
    let mut authority = Authority::new();
    let (member, runtime) = recovered_member(&mut authority, "survivor");
    let session = SessionId("survivor-session".to_string());
    MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::MarkMemberOperationOwnerEnded {
            agent_identity: member.clone(),
        },
    )
    .expect("the end of the owner is taken");
    assert!(
        marked(&authority, "survivor")
            && !authority
                .state()
                .member_session_bindings
                .contains_key(&member),
        "the member is marked and sits on no session"
    );
    let release = |authority: &mut Authority| {
        MobMachineMutator::apply(
            authority,
            MobMachineInput::ReleaseMemberOperationOwner {
                agent_identity: member.clone(),
                conditioned: false,
                closed_live_registration: false,
                reports_to_owner: true,
                agent_runtime_id: runtime.clone(),
                fence_token: FenceToken(7),
                session_id: session.clone(),
            },
        )
        .expect("the release is taken")
    };

    let before = authority.state().clone();
    let unbound = release(&mut authority);
    let unbound_changes_nothing = unbound.effects().is_empty() && authority.state() == &before;

    let provided = authority
        .apply_signal(Signal::RecoverMemberSessionBinding {
            agent_identity: member.clone(),
            agent_runtime_id: runtime.clone(),
            bridge_session_id: session.clone(),
            replacing: None,
        })
        .expect("the provision of a session is taken");
    let authorized = provided.effects().iter().any(|effect| {
        matches!(
            effect,
            MobMachineEffect::SessionProvisionOperationOwnerAuthorized { .. }
        )
    });
    let said_ended = provided.effects().iter().any(|effect| {
        matches!(
            effect,
            MobMachineEffect::SessionProvisionOperationOwnerEnded { agent_identity, session_id }
                if agent_identity == &member && session_id == &session
        )
    });
    let bound = authority.state().member_session_bindings.get(&member) == Some(&session);
    let dormant = authority.state().member_materialization.get(&member)
        == Some(&MemberMaterializationPhase::Dormant);
    let marked_after_provision = marked(&authority, "survivor");

    let wake = MobMachineMutator::apply(
        &mut authority,
        MobMachineInput::WakeMember {
            agent_identity: member.clone(),
            cause: MemberWakeCause::Boot,
            observed_missing: false,
            input_class: PeerInputClass::Content,
            sender_waking: false,
        },
    )
    .expect("the wake is taken");
    let wake_refused = wake.effects().iter().any(|effect| {
        matches!(
            effect,
            MobMachineEffect::MemberWakeRefusedOperationOwnerEnded { agent_identity, .. }
                if agent_identity == &member
        )
    });
    let still_dormant = authority.state().member_materialization.get(&member)
        == Some(&MemberMaterializationPhase::Dormant);

    let lifted = release(&mut authority);
    let recorded = lifted.effects().iter().any(|effect| {
        matches!(
            effect,
            MobMachineEffect::MemberReleasedFromOperationOwner { agent_identity }
                if agent_identity == &member
        )
    });
    println!(
        "MARKED MEMBER ON NO SESSION | a release before a session: changes \
         nothing={unbound_changes_nothing} | the provision: operation owner \
         authorized={authorized}, said ended={said_ended}, bound={bound}, dormant={dormant}, still \
         marked={marked_after_provision} | its wake refused as owner ended={wake_refused}, still \
         dormant={still_dormant} | the release on its session: recorded={recorded}, marked={}, \
         released={}",
        marked(&authority, "survivor"),
        released(&authority, "survivor")
    );
    assert!(
        unbound_changes_nothing,
        "a release aimed at a member on no session records nothing and changes nothing"
    );
    assert!(
        !authorized && said_ended,
        "the provision authorizes no operation owner and says the owner ended"
    );
    assert!(
        bound && dormant && marked_after_provision,
        "the provision gives the member its binding: it is Dormant and still marked"
    );
    assert!(
        wake_refused && still_dormant,
        "the marked member's wake is refused as one whose operation owner ended"
    );
    assert!(
        recorded && !marked(&authority, "survivor") && released(&authority, "survivor"),
        "the release that names its incarnation on its session lifts the hold"
    );
}

/// The printed form of every guard of `arm` that reads all three facts of
/// the incarnation a lift is aimed at: the runtime id a member's identity
/// maps to, its fence token and its session binding.
fn guards_reading_the_incarnation(arm: &TransitionSchema) -> Vec<&str> {
    const INCARNATION: [&str; 3] = [
        "identity_to_runtime",
        "identity_runtime_fence_tokens",
        "member_session_bindings",
    ];
    arm.guards
        .iter()
        .filter(|guard| INCARNATION.iter().all(|name| holds_name(&guard.expr, name)))
        .map(|guard| guard.name.as_str())
        .collect()
}

/// A lift of the hold (the release of a member from its operation owner,
/// and the unmark of an end that was not applied) is aimed at one
/// incarnation of the member on its session. Twelve arms take the two
/// inputs, in a running, a stopped and a completed mob. The six that change
/// a fact require, by a guard named `scope_current`, that the runtime id,
/// the fence token and the session the input names are the member's own.
/// The six that change nothing take every other lift: the complement is one
/// more alternative of the guard that names what is not recorded. So a lift
/// aimed at another incarnation or session is taken, changes nothing and
/// emits nothing, in every phase the inputs are taken in.
#[test]
fn every_arm_that_takes_a_lift_of_the_hold_asks_which_incarnation_it_is_aimed_at() {
    let machine = mob_machine();
    let mut asked: Vec<(String, bool, String)> = machine
        .transitions
        .iter()
        .filter(|arm| {
            matches!(
                arm.on.variant_str(),
                "ReleaseMemberOperationOwner" | "UnmarkMemberOperationOwnerEnded"
            )
        })
        .map(|arm| {
            (
                arm.name.as_str().to_string(),
                !arm.updates.is_empty(),
                guards_reading_the_incarnation(arm).join("+"),
            )
        })
        .collect();
    asked.sort_unstable();
    println!(
        "ARMS THAT TAKE A LIFT OF THE HOLD | {}",
        asked
            .iter()
            .map(|(name, changes, guards)| format!(
                "{name} changes a fact={changes} guards reading the incarnation=[{guards}]"
            ))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let expected =
        |name: &str, changes: bool, guard: &str| (name.to_string(), changes, guard.to_string());
    assert_eq!(
        asked,
        [
            expected(
                "ReleaseMemberOperationOwnerNothingRecorded",
                false,
                "nothing_to_record"
            ),
            expected(
                "ReleaseMemberOperationOwnerNothingRecordedCompleted",
                false,
                "nothing_to_record"
            ),
            expected(
                "ReleaseMemberOperationOwnerNothingRecordedStopped",
                false,
                "nothing_to_record"
            ),
            expected("ReleaseMemberOperationOwnerRecorded", true, "scope_current"),
            expected(
                "ReleaseMemberOperationOwnerRecordedCompleted",
                true,
                "scope_current"
            ),
            expected(
                "ReleaseMemberOperationOwnerRecordedStopped",
                true,
                "scope_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedCompleted",
                true,
                "scope_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedNoChange",
                false,
                "not_marked_or_scope_not_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedNoChangeCompleted",
                false,
                "not_marked_or_scope_not_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedNoChangeStopped",
                false,
                "not_marked_or_scope_not_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedRunning",
                true,
                "scope_current"
            ),
            expected(
                "UnmarkMemberOperationOwnerEndedStopped",
                true,
                "scope_current"
            ),
        ],
        "every arm that takes a lift of the hold reads the incarnation the lift names"
    );
}

/// A lift of the hold cannot be built without the incarnation it is aimed
/// at: the release names a runtime id, a fence token and a session, and the
/// unmark a runtime id and a fence token, none of them optional. The
/// unmark's session is optional because a seated member can sit on none;
/// it is compared as it is given.
#[test]
fn a_lift_of_the_hold_cannot_be_built_without_the_incarnation_it_is_aimed_at() {
    let machine = mob_machine();
    let fields_of = |input: &str| -> Vec<(String, bool)> {
        machine
            .inputs
            .variants
            .iter()
            .find(|variant| holds_name(&variant.name, input))
            .unwrap_or_else(|| panic!("MobMachine takes {input}"))
            .fields
            .iter()
            .map(|field| {
                (
                    quoted_names(&field.name).join(""),
                    matches!(field.ty, TypeRef::Option(_)),
                )
            })
            .collect()
    };
    let release = fields_of("ReleaseMemberOperationOwner");
    let unmark = fields_of("UnmarkMemberOperationOwnerEnded");
    let printed = |fields: &[(String, bool)]| {
        fields
            .iter()
            .map(|(name, optional)| format!("{name} optional={optional}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!(
        "FIELDS OF A LIFT OF THE HOLD | release: {} | unmark: {}",
        printed(&release),
        printed(&unmark)
    );
    let field = |name: &str, optional: bool| (name.to_string(), optional);
    assert_eq!(
        release,
        [
            field("agent_identity", false),
            field("conditioned", false),
            field("closed_live_registration", false),
            field("reports_to_owner", false),
            field("agent_runtime_id", false),
            field("fence_token", false),
            field("session_id", false),
        ],
        "the release names its whole incarnation and session"
    );
    assert_eq!(
        unmark,
        [
            field("agent_identity", false),
            field("agent_runtime_id", false),
            field("fence_token", false),
            field("session_id", true),
        ],
        "the unmark names its incarnation; its session is given as the member sat"
    );
}

/// A live edit's observation of reporters affects only the current
/// incarnation's release verdict. The three optional scope facts and
/// their guards are unchanged. Every arm is a pure verdict (no update, the one
/// effect `MemberReleaseClassified`) under one guard, `scope_current` or
/// `scope_stale`, that reads the member's runtime id, fence token and
/// session binding; the two guards are taken in the same phases, each of
/// Running, Stopped, Completed and Destroyed. Each guard's expression is
/// pinned whole, spelled out comparison by comparison: `scope_current` is
/// an unscoped release or all three facts equal to the scope's, and
/// `scope_stale` is a scoped release with any of the three unequal, so a
/// comparison turned around or a fact dropped from either is seen.
#[test]
fn the_release_verdict_keeps_its_scope_guards_for_live_edits() {
    let machine = mob_machine();
    let fields: Vec<(String, bool)> = machine
        .inputs
        .variants
        .iter()
        .find(|variant| holds_name(&variant.name, "ClassifyMemberRelease"))
        .expect("MobMachine takes ClassifyMemberRelease")
        .fields
        .iter()
        .map(|field| {
            (
                quoted_names(&field.name).join(""),
                matches!(field.ty, TypeRef::Option(_)),
            )
        })
        .collect();
    let mut arms: Vec<(String, String, bool, String)> = machine
        .transitions
        .iter()
        .filter(|arm| arm.on.variant_str() == "ClassifyMemberRelease")
        .map(|arm| {
            let guards = arm
                .guards
                .iter()
                .filter(|guard| !guard.name.is_empty())
                .map(|guard| {
                    format!(
                        "{} reads the incarnation={}",
                        guard.name,
                        guards_reading_the_incarnation(arm).contains(&guard.name.as_str())
                    )
                })
                .collect::<Vec<_>>()
                .join("+");
            let from = arm
                .from
                .iter()
                .map(|phase| quoted_names(phase).join(""))
                .collect::<Vec<_>>()
                .join("+");
            let emits = arm
                .emit
                .iter()
                .map(|emit| quoted_names(&emit.variant).join(""))
                .collect::<Vec<_>>()
                .join("+");
            (from, guards, arm.updates.is_empty(), emits)
        })
        .collect();
    arms.sort_unstable();
    println!(
        "THE RELEASE VERDICT | fields {} | arms {}",
        fields
            .iter()
            .map(|(name, optional)| format!("{name} optional={optional}"))
            .collect::<Vec<_>>()
            .join(", "),
        arms.iter()
            .map(|(from, guards, pure, emits)| format!(
                "from {from}: {guards}, no update={pure}, emits {emits}"
            ))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let field = |name: &str, optional: bool| (name.to_string(), optional);
    assert_eq!(
        fields,
        [
            field("agent_identity", false),
            field("scope_agent_runtime_id", true),
            field("scope_fence_token", true),
            field("scope_session_id", true),
            field("has_dependents_for_edit", false),
        ],
        "the edit observation is explicit and the scope stays optional"
    );
    let arm = |from: &str, guard: &str| {
        (
            from.to_string(),
            format!("{guard} reads the incarnation=true"),
            true,
            "MemberReleaseClassified".to_string(),
        )
    };
    assert_eq!(
        arms,
        [
            arm("Completed", "scope_current"),
            arm("Completed", "scope_stale"),
            arm("Destroyed", "scope_current"),
            arm("Destroyed", "scope_stale"),
            arm("Running", "scope_current"),
            arm("Running", "scope_stale"),
            arm("Stopped", "scope_current"),
            arm("Stopped", "scope_stale"),
        ],
        "every arm of the verdict is a pure verdict under its one released guard"
    );
    let mut spelled: Vec<(String, String)> = machine
        .transitions
        .iter()
        .filter(|arm| arm.on.variant_str() == "ClassifyMemberRelease")
        .flat_map(|arm| arm.guards.iter())
        .filter(|guard| !guard.name.is_empty())
        .map(|guard| (guard.name.as_str().to_string(), spelled_out(&guard.expr)))
        .collect();
    spelled.sort_unstable();
    spelled.dedup();
    println!(
        "THE RELEASE VERDICT'S GUARDS | {}",
        spelled
            .iter()
            .map(|(name, expression)| format!("{name}: {expression}"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let guard = |name: &str, expression: &str| (name.to_string(), expression.to_string());
    assert_eq!(
        spelled,
        [
            guard(
                "scope_current",
                "scope_agent_runtime_id == None \
                 || (self.identity_to_runtime.get(agent_identity) == scope_agent_runtime_id \
                 && self.identity_runtime_fence_tokens.get(agent_identity) == scope_fence_token \
                 && self.member_session_bindings.get(agent_identity) == scope_session_id)"
            ),
            guard(
                "scope_stale",
                "scope_agent_runtime_id != None \
                 && (self.identity_to_runtime.get(agent_identity) != scope_agent_runtime_id \
                 || self.identity_runtime_fence_tokens.get(agent_identity) != scope_fence_token \
                 || self.member_session_bindings.get(agent_identity) != scope_session_id)"
            ),
        ],
        "each guard holds its released expression, the same in every phase"
    );
}

/// A guard's expression spelled out, for the shapes the release verdict's
/// guards are made of: alternatives, conjunctions, comparisons, an input's
/// field, `None`, and a map's value looked up under a key (absent as
/// `None`). Any other shape is printed as the schema holds it, so a guard
/// that grows one is still compared whole.
fn spelled_out(expr: &Expr) -> String {
    let joined = |parts: &[Expr], with: &str| {
        parts
            .iter()
            .map(|part| match part {
                Expr::And(_) | Expr::Or(_) => format!("({})", spelled_out(part)),
                _ => spelled_out(part),
            })
            .collect::<Vec<_>>()
            .join(with)
    };
    match expr {
        Expr::Or(parts) => joined(parts, " || "),
        Expr::And(parts) => joined(parts, " && "),
        Expr::Eq(left, right) => format!("{} == {}", spelled_out(left), spelled_out(right)),
        Expr::Neq(left, right) => format!("{} != {}", spelled_out(left), spelled_out(right)),
        Expr::None => "None".to_string(),
        Expr::Binding(name) => name.clone(),
        Expr::IfElse {
            condition,
            then_expr,
            else_expr,
        } => match (&**condition, &**then_expr, &**else_expr) {
            (Expr::MapContainsKey { map, key }, Expr::Some(read), Expr::None)
                if matches!(
                    &**read,
                    Expr::MapGet { map: read_map, key: read_key } if read_map == map && read_key == key
                ) && matches!(&**map, Expr::Field(_)) =>
            {
                format!(
                    "self.{}.get({})",
                    quoted_names(map).join(""),
                    spelled_out(key)
                )
            }
            _ => format!("{expr:?}"),
        },
        other => format!("{other:?}"),
    }
}

/// The input by which the explicit resume records a member Dormant: one
/// marked as a member whose operation owner ended, Live by MobMachine, that
/// the resume found without a live session.
const RECORD_DORMANT: &str = "RecordExplicitResumeMemberOperationOwnerEndedDormant";

/// The arm of that input whose name ends in `suffix`.
fn record_dormant_arm<'a>(machine: &'a MachineSchema, suffix: &str) -> &'a TransitionSchema {
    let name = format!("{RECORD_DORMANT}{suffix}");
    machine
        .transitions
        .iter()
        .find(|arm| arm.name.as_str() == name)
        .unwrap_or_else(|| panic!("MobMachine holds no arm {name}"))
}

/// The names of an arm's named guards, in the order they are declared.
fn named_guards(arm: &TransitionSchema) -> Vec<&str> {
    arm.guards
        .iter()
        .filter(|guard| !guard.name.is_empty())
        .map(|guard| guard.name.as_str())
        .collect()
}

/// One update in words: the field, what is done to it and the names it is
/// done with.
fn update_in_words(update: &Update) -> String {
    match update {
        Update::MapInsert { field, key, value } => format!(
            "{}[{}] = {}",
            quoted_names(field).join(""),
            quoted_names(key).join("."),
            quoted_names(value).last().cloned().unwrap_or_default()
        ),
        Update::MapRemove { field, key } => format!(
            "{} remove {}",
            quoted_names(field).join(""),
            quoted_names(key).join(".")
        ),
        Update::SetRemove { field, value } => format!(
            "{} remove {}",
            quoted_names(field).join(""),
            quoted_names(value).join(".")
        ),
        other => format!("{other:?}"),
    }
}

/// The explicit resume records a member Dormant by an input of its own,
/// declared after every input declared before it (the kernel's `Input` and
/// `InputKind` follow the list's order, so no earlier input's position may
/// move), with the fields of the member authorization: the resume
/// attempt, the member and the binding the resume names for it. The input
/// has four arms, two in a running and two in a stopped mob. The recording
/// arm of each phase requires what the member authorization's answer for a
/// marked member requires (the open resume attempt, not cancelled, no resume
/// work for the member, no host preparation owed, the mark), that the member
/// holds no release, is a local member, is Live, and that the binding names
/// the current definition and the member's own incarnation, fence and
/// session. It writes what the release of a live registration writes: the
/// member's phase becomes Dormant, its registration's epoch goes, and its
/// incarnation leaves the three startup sets. It writes neither the mark nor
/// the release, so the member stays marked and not released, and it answers
/// by the one effect that says the member's operation owner ended.
#[test]
fn the_explicit_resume_records_a_marked_live_member_it_found_without_a_session_dormant() {
    const OWN_EFFECT: &str = "ExplicitResumeMemberOperationOwnerEnded";
    let machine = mob_machine();
    let fields: Vec<String> = machine
        .inputs
        .variants
        .iter()
        .find(|variant| holds_name(&variant.name, RECORD_DORMANT))
        .map(|variant| {
            variant
                .fields
                .iter()
                .map(|field| quoted_names(&field.name).join(""))
                .collect()
        })
        .unwrap_or_default();
    let declared: Vec<String> = machine
        .inputs
        .variants
        .iter()
        .map(|variant| quoted_names(&variant.name).join(""))
        .collect();
    let position = |name: &str| {
        declared
            .iter()
            .position(|input| input == name)
            .unwrap_or_else(|| panic!("MobMachine declares no input {name}"))
    };
    // The last input 0.9.19 published.
    let published_last = position("AuthorizeExternalPeerReciprocalTrustRemoval");
    let record_position = position(RECORD_DORMANT);
    let mut arms: Vec<(&str, String, String)> = machine
        .transitions
        .iter()
        .filter(|arm| arm.on.variant_str() == RECORD_DORMANT)
        .map(|arm| {
            (
                arm.name.as_str(),
                quoted_names(&arm.from).join("+"),
                quoted_names(&arm.to).join(""),
            )
        })
        .collect();
    arms.sort_unstable();
    println!(
        "THE RECORD OF A MEMBER FOUND WITHOUT A SESSION | fields {} | declared at position \
         {record_position} of {}, after {} | arms {}",
        fields.join(", "),
        declared.len(),
        declared[record_position.saturating_sub(1)],
        arms.iter()
            .map(|(name, from, to)| format!("{name} from={from} to={to}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert_eq!(
        fields,
        ["attempt", "agent_identity", "binding"],
        "the input holds the fields of the member authorization"
    );
    assert_eq!(
        published_last, 259,
        "no input stands among the inputs 0.9.19 published"
    );
    // The record was appended as the ninth input after the last one 0.9.19
    // published, directly after the release of a member's operation owner.
    // Later inputs may follow it, but may not displace it or an input
    // declared before it.
    for (offset, name) in [
        "ResolvePeerWakeAdmission",
        "BeginMemberReleaseClose",
        "ResolveMemberReleaseClosed",
        "EndMemberReleaseClose",
        "ClearOwnerArchiveCleanup",
        "MarkMemberOperationOwnerEnded",
        "UnmarkMemberOperationOwnerEnded",
        "ReleaseMemberOperationOwner",
        RECORD_DORMANT,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            position(name),
            published_last + 1 + offset,
            "{name} keeps the position it was appended at"
        );
    }
    let arm = |suffix: &str, phase: &str| {
        (
            format!("{RECORD_DORMANT}{suffix}"),
            phase.to_string(),
            phase.to_string(),
        )
    };
    assert_eq!(
        arms.iter()
            .map(|(name, from, to)| (name.to_string(), from.clone(), to.clone()))
            .collect::<Vec<_>>(),
        [
            arm("NoChangeRunning", "Running"),
            arm("NoChangeStopped", "Stopped"),
            arm("Running", "Running"),
            arm("Stopped", "Stopped"),
        ],
        "the input has two arms in a running and two in a stopped mob, and none leaves its phase"
    );
    for phase in ["Running", "Stopped"] {
        let arm = record_dormant_arm(&machine, phase);
        let updates: Vec<String> = flattened(&arm.updates)
            .into_iter()
            .map(update_in_words)
            .collect();
        let emits: Vec<String> = arm
            .emit
            .iter()
            .map(|emit| quoted_names(&emit.variant).join(""))
            .collect();
        println!(
            "THE RECORDING ARM IN A {phase} MOB | guards {} | updates {} | writes the mark={} | \
             writes the release={} | emits {}",
            named_guards(arm).join(", "),
            updates.join("; "),
            writes(arm, MARK),
            writes(arm, RELEASE),
            emits.join(", ")
        );
        assert_eq!(
            named_guards(arm),
            [
                "exact_resume_attempt",
                "resume_not_cancelled",
                "member_work_not_pending",
                "host_preparation_settled",
                "operation_owner_ended",
                "not_released_from_owner",
                "member_local",
                "member_live",
                "current_definition",
                "current_runtime",
                "current_fence",
                "current_session",
            ],
            "the recording arm in a {phase} mob: what it requires"
        );
        assert_eq!(
            updates,
            [
                "member_materialization[agent_identity] = Dormant",
                "member_materialization_epoch remove agent_identity",
                "member_startup_binding_requested remove binding.agent_runtime_id",
                "member_startup_runtime_ready remove binding.agent_runtime_id",
                "member_startup_ready remove binding.agent_runtime_id",
            ],
            "the recording arm in a {phase} mob: what it writes"
        );
        assert!(
            !writes(arm, MARK) && !writes(arm, RELEASE),
            "the member stays marked and not released"
        );
        assert_eq!(
            emits,
            [OWN_EFFECT],
            "the arm answers by the effect that says the member's operation owner ended"
        );
    }
}

/// One requirement of the record's guards in words: `spelled_out`, with the
/// further shapes these guards are made of (a constant, a field of the
/// state, a field of the binding, `Some`, a set's or a map's membership and
/// a phase by its name).
fn requirement_in_words(expr: &Expr) -> String {
    let name = |value: &dyn std::fmt::Debug| quoted_names(&value).join("");
    match expr {
        Expr::Eq(left, right) => format!(
            "{} == {}",
            requirement_in_words(left),
            requirement_in_words(right)
        ),
        Expr::Neq(left, right) => format!(
            "{} != {}",
            requirement_in_words(left),
            requirement_in_words(right)
        ),
        Expr::Bool(value) => value.to_string(),
        Expr::Field(field) => format!("self.{}", name(field)),
        Expr::FieldAccess { base, field } => {
            format!("{}.{}", requirement_in_words(base), name(field))
        }
        Expr::Some(inner) => format!("Some({})", requirement_in_words(inner)),
        Expr::Contains { collection, value } => format!(
            "{}.contains({})",
            requirement_in_words(collection),
            requirement_in_words(value)
        ),
        Expr::MapContainsKey { map, key } => format!(
            "{}.contains_key({})",
            requirement_in_words(map),
            requirement_in_words(key)
        ),
        Expr::NamedVariant { variant, .. } => name(variant),
        Expr::Variant(variant) => variant.clone(),
        other => spelled_out(other),
    }
}

/// The opposite of one requirement, for the shapes the recording arm's
/// guards are made of: a comparison with `true` or `false` turns its
/// constant, any other equality becomes an inequality and the reverse.
fn opposite(expr: &Expr) -> Expr {
    match expr {
        Expr::Eq(left, right) => match right.as_ref() {
            Expr::Bool(value) => Expr::Eq(left.clone(), Box::new(Expr::Bool(!value))),
            _ => Expr::Neq(left.clone(), right.clone()),
        },
        Expr::Neq(left, right) => Expr::Eq(left.clone(), right.clone()),
        other => Expr::Not(Box::new(other.clone())),
    }
}

/// Every other state takes the record and changes nothing. In each phase
/// the second arm has one guard, and its alternatives are, one for one and
/// in order, the opposites of the recording arm's requirements: a resume
/// attempt that is not the open one, a cancelled resume, resume work
/// recorded for the member, a host preparation owed, a member that is not
/// marked, one that holds a release, a placed member, a member that is not
/// Live, and a binding that names another definition, incarnation, fence or
/// session. So exactly one of the two arms takes the input in every state of
/// a running and of a stopped mob. The second arm writes nothing and emits
/// nothing.
#[test]
fn the_record_of_a_member_found_without_a_session_changes_nothing_in_any_other_state() {
    let machine = mob_machine();
    for phase in ["Running", "Stopped"] {
        let recording = record_dormant_arm(&machine, phase);
        let other = record_dormant_arm(&machine, &format!("NoChange{phase}"));
        let required: Vec<&Expr> = recording
            .guards
            .iter()
            .filter(|guard| !guard.name.is_empty())
            .flat_map(|guard| match &guard.expr {
                Expr::And(parts) => parts.iter().collect::<Vec<_>>(),
                single => vec![single],
            })
            .collect();
        let opposites: Vec<Expr> = required.iter().map(|expr| opposite(expr)).collect();
        let alternatives: Vec<&Expr> = other
            .guards
            .iter()
            .filter(|guard| !guard.name.is_empty())
            .flat_map(|guard| match &guard.expr {
                Expr::Or(parts) => parts.iter().collect::<Vec<_>>(),
                single => vec![single],
            })
            .collect();
        println!(
            "THE OTHER ARM IN A {phase} MOB | guards {} | {} | no update={} | emits {}",
            named_guards(other).join(", "),
            required
                .iter()
                .zip(&alternatives)
                .map(|(required, alternative)| format!(
                    "[{}] against [{}]",
                    requirement_in_words(required),
                    requirement_in_words(alternative)
                ))
                .collect::<Vec<_>>()
                .join(" | "),
            other.updates.is_empty(),
            other.emit.len()
        );
        assert_eq!(
            named_guards(other),
            ["nothing_to_record"],
            "the other arm in a {phase} mob has one guard"
        );
        assert_eq!(
            alternatives
                .iter()
                .map(|expr| requirement_in_words(expr))
                .collect::<Vec<_>>(),
            opposites
                .iter()
                .map(requirement_in_words)
                .collect::<Vec<_>>(),
            "its alternatives are the opposites of the recording arm's requirements, one for one"
        );
        assert!(
            alternatives.len() == opposites.len()
                && alternatives
                    .iter()
                    .zip(&opposites)
                    .all(|(alternative, expected)| *alternative == expected),
            "and they are the same expressions, not only the same words"
        );
        assert!(
            other.updates.is_empty() && other.emit.is_empty(),
            "the other arm in a {phase} mob writes nothing and emits nothing"
        );
    }
}

/// A member wired to a placed member is recorded like any other: no arm of
/// the record reads the wiring, calls a helper or asks about any member but
/// its own. The one read of the placements is the recording arm's
/// requirement that the member itself is a local member (and its opposite
/// in the other arm): a placed member's phase is its member host's to say.
#[test]
fn the_record_of_a_member_found_without_a_session_asks_nothing_about_a_placed_peer() {
    let machine = mob_machine();
    let own_placement = |expr: &Expr| {
        matches!(
            expr,
            Expr::Eq(left, right)
                if matches!(right.as_ref(), Expr::Bool(_))
                    && matches!(
                        left.as_ref(),
                        Expr::MapContainsKey { map, key }
                            if holds_name(map, "member_placement")
                                && **key == Expr::Binding("agent_identity".to_string())
                    )
        )
    };
    let mut read: Vec<String> = Vec::new();
    for suffix in ["Running", "Stopped", "NoChangeRunning", "NoChangeStopped"] {
        let arm = record_dormant_arm(&machine, suffix);
        let parts: Vec<&Expr> = arm
            .guards
            .iter()
            .filter(|guard| !guard.name.is_empty())
            .flat_map(|guard| match &guard.expr {
                Expr::And(parts) | Expr::Or(parts) => parts.iter().collect::<Vec<_>>(),
                single => vec![single],
            })
            .collect();
        let printed = |expr: &Expr| format!("{expr:?}");
        let wiring = parts
            .iter()
            .filter(|part| holds_name(*part, "wiring_edges"))
            .count();
        let helpers = parts
            .iter()
            .filter(|part| printed(part).contains("Call {"))
            .count();
        let quantified = parts
            .iter()
            .filter(|part| printed(part).contains("Quantified {"))
            .count();
        let placements = parts
            .iter()
            .filter(|part| holds_name(*part, "member_placement"))
            .count();
        let own = parts.iter().filter(|part| own_placement(part)).count();
        read.push(format!(
            "{suffix}: wiring={wiring} helpers={helpers} quantified={quantified} \
             placements={placements} of them the member's own={own}"
        ));
    }
    println!("THE RECORD AND A PLACED PEER | {}", read.join(" | "));
    assert_eq!(
        read,
        ["Running", "Stopped", "NoChangeRunning", "NoChangeStopped"].map(|suffix| format!(
            "{suffix}: wiring=0 helpers=0 quantified=0 placements=1 of them the member's own=1"
        )),
        "no arm of the record asks about a member's wiring or about another member's placement"
    );
}
