//! The mob status read: for the members of one mob, the work each has in
//! flight, the deliveries parked behind its admission and its health class,
//! beside the limit that bounds the parked deliveries.
//!
//! Every fact is read where its owner publishes it and nothing is kept
//! here: the work in flight and the health class are MobMachine's, as it
//! last recorded them ([`meerkat_mob::MobHandle::member_recorded_progress`]),
//! the parked deliveries are the mob actor's lane gauge
//! ([`meerkat_mob::MobHandle::member_admission_backlog`]), and the limit is
//! the mob's own ([`meerkat_mob::MobHandle::member_admission_limits`]).
//! Reading these facts enters no actor queue, reads no session and wakes no
//! member.
//!
//! Each row is its own reading, taken after the members are listed, and the
//! answer is no snapshot of the mob at one instant: a member retired between
//! the listing and its row still has a row, and in that narrow window its
//! recorded facts read `not_observed`, never observed.
//!
//! A fact a read does not hold is said so and never read as a zero: a fact
//! is `observed` with its value or `not_observed` with its cause. A named
//! member the caller is shown no member under reads `hidden`, with its name
//! and no fact, whether a member holds the name or none does. Who may read
//! which member is the door's to judge; this module only shapes the answer.

use meerkat_mob::ids::AgentIdentity;
use meerkat_mob::{MemberAdmissionBacklogSnapshot, MemberHealthClass, MobHandle};
use serde::Serialize;
use serde_json::Value;

/// The most members one request may name.
pub(crate) const MAX_NAMED_MEMBERS: usize = 256;

/// One fact of a member's status: observed with its value, or not observed
/// with the cause. An observed zero and a fact the read does not hold never
/// read alike.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum StatusFact<T> {
    Observed { value: T },
    NotObserved { cause: NotObservedCause },
}

/// Why a fact of a member's status is not observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NotObservedCause {
    /// The mob has recorded no observation of the member's progress yet. It
    /// records one when a status read (`meta/member_status`) observes the
    /// member: the member's session answers the read within the time the
    /// read waits for it. A read that meets the member in a turn longer than
    /// that wait is answered and records nothing, so a member can read so
    /// however often its status was read.
    /// A member that is not running needs none: it reads observed, with no
    /// work and healthy.
    NeverObserved,
}

/// What the read answers for one member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub(crate) enum MemberStatusAnswer {
    /// The member's facts.
    Facts {
        /// The work the mob holds in flight for the member, as MobMachine
        /// last recorded it.
        in_flight_work: StatusFact<u64>,
        /// The deliveries parked behind the member's admission now.
        admission_parked: StatusFact<u64>,
        /// The member's health class, as MobMachine last recorded it.
        health: StatusFact<MemberHealthClass>,
    },
    /// The caller is shown no member under this name: the access rules
    /// refuse it the name, or no member it may see holds it. The two read
    /// alike. Nothing but the name is in the row.
    Hidden,
    /// The mob holds no member under this name. Only a caller who is shown
    /// every member, an administrator, reads it.
    Unknown,
}

/// One member's row of the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct MemberStatusRow {
    /// The member, as the request named it or as the mob lists it.
    pub(crate) identity: String,
    #[serde(flatten)]
    pub(crate) answer: MemberStatusAnswer,
}

/// Whether the answer can have left members out. It is decided by the
/// caller's standing and never by what the mob holds: every caller who is
/// not an administrator reads `may_be_incomplete` whether or not a member
/// was left out. Only an administrator's answer is `complete`, and only
/// where it was counted ([`view_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StatusView {
    Complete,
    MayBeIncomplete,
}

/// The view of an answer of `answered` rows where a complete one holds
/// `owed`: a row for each roster entry read, or for each name the request
/// names. `complete` is said only to an administrator and only when the
/// two counts are equal, so an entry the listing left out (a generated
/// runtime id that is not its identity's current one, an entry whose
/// binding could not be read, or a row any later filter dropped) reads
/// `may_be_incomplete`.
pub(crate) fn view_of(administrator: bool, answered: usize, owed: usize) -> StatusView {
    if administrator && answered == owed {
        StatusView::Complete
    } else {
        StatusView::MayBeIncomplete
    }
}

/// The limits in force for the depths the answer carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct MobStatusLimits {
    /// The most deliveries one member's admission lane parks.
    pub(crate) member_admission_lane_capacity: usize,
}

/// The answer of the read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct MobStatusAnswer {
    pub(crate) view: StatusView,
    pub(crate) limits: MobStatusLimits,
    pub(crate) members: Vec<MemberStatusRow>,
}

/// The members a request names under `members`: `None` when it names none
/// (no `members`, or `null`: the read then lists the members its caller may
/// view), else each name once, in the order given. An empty list names no
/// member and is answered no row.
pub(crate) fn requested_members(params: &Value) -> Result<Option<Vec<String>>, String> {
    let Some(members) = params.get("members") else {
        return Ok(None);
    };
    if members.is_null() {
        return Ok(None);
    }
    let Some(members) = members.as_array() else {
        return Err("members must be an array of member names".to_string());
    };
    if members.len() > MAX_NAMED_MEMBERS {
        return Err(format!(
            "members names at most {MAX_NAMED_MEMBERS} members in one request"
        ));
    }
    let mut names: Vec<String> = Vec::with_capacity(members.len());
    for member in members {
        let Some(name) = member
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Err("members must be an array of member names".to_string());
        };
        if !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    Ok(Some(names))
}

/// The limits in force on `handle`'s mob for the depths the read carries.
pub(crate) fn limits_of(handle: &MobHandle) -> MobStatusLimits {
    MobStatusLimits {
        member_admission_lane_capacity: handle.member_admission_limits().lane_capacity,
    }
}

/// The facts of the member `identity` of `handle`'s mob, with the parked
/// deliveries read from `backlog`, one reading of the lane gauge taken for
/// the whole answer.
pub(crate) async fn member_facts(
    handle: &MobHandle,
    backlog: &MemberAdmissionBacklogSnapshot,
    identity: &AgentIdentity,
) -> MemberStatusAnswer {
    let parked = backlog.parked.get(identity).copied().unwrap_or(0);
    let admission_parked = StatusFact::Observed {
        value: u64::try_from(parked).unwrap_or(u64::MAX),
    };
    match handle.member_recorded_progress(identity).await {
        Some(progress) => MemberStatusAnswer::Facts {
            in_flight_work: StatusFact::Observed {
                value: progress.in_flight_work,
            },
            admission_parked,
            health: StatusFact::Observed {
                value: progress.health,
            },
        },
        None => MemberStatusAnswer::Facts {
            in_flight_work: StatusFact::NotObserved {
                cause: NotObservedCause::NeverObserved,
            },
            admission_parked,
            health: StatusFact::NotObserved {
                cause: NotObservedCause::NeverObserved,
            },
        },
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A hidden row holds its name and that word and nothing else, and an
    /// observed zero is spelled with its value.
    #[test]
    fn a_hidden_row_holds_no_fact_and_an_observed_zero_is_spelled() {
        let hidden = MemberStatusRow {
            identity: "delivery".to_string(),
            answer: MemberStatusAnswer::Hidden,
        };
        assert_eq!(
            serde_json::to_value(&hidden).unwrap(),
            json!({ "identity": "delivery", "answer": "hidden" })
        );
        let facts = MemberStatusRow {
            identity: "router".to_string(),
            answer: MemberStatusAnswer::Facts {
                in_flight_work: StatusFact::Observed { value: 0 },
                admission_parked: StatusFact::Observed { value: 0 },
                health: StatusFact::NotObserved {
                    cause: NotObservedCause::NeverObserved,
                },
            },
        };
        assert_eq!(
            serde_json::to_value(&facts).unwrap(),
            json!({
                "identity": "router",
                "answer": "facts",
                "in_flight_work": { "state": "observed", "value": 0 },
                "admission_parked": { "state": "observed", "value": 0 },
                "health": { "state": "not_observed", "cause": "never_observed" },
            })
        );
    }

    /// A request names each member once, in the order given, and a value
    /// that is no list of names is refused.
    #[test]
    fn the_named_members_are_read_once_each_and_a_malformed_list_is_refused() {
        assert_eq!(requested_members(&json!({})), Ok(None));
        assert_eq!(requested_members(&json!({ "members": null })), Ok(None));
        assert_eq!(
            requested_members(&json!({ "members": ["b", "a", "b"] })),
            Ok(Some(vec!["b".to_string(), "a".to_string()]))
        );
        for malformed in [
            json!({ "members": "a" }),
            json!({ "members": [7] }),
            json!({ "members": [""] }),
        ] {
            assert!(requested_members(&malformed).is_err(), "{malformed}");
        }
        let many: Vec<String> = (0..=MAX_NAMED_MEMBERS).map(|n| format!("m{n}")).collect();
        assert!(requested_members(&json!({ "members": many })).is_err());
    }

    /// `complete` is said where it was counted: to an administrator whose
    /// answer holds a row for every entry owed. One entry skipped reads
    /// `may_be_incomplete`, and so does every other caller, whatever the
    /// counts.
    #[test]
    fn complete_is_said_only_to_an_administrator_whose_answer_holds_every_row() {
        assert_eq!(view_of(true, 3, 3), StatusView::Complete);
        assert_eq!(view_of(true, 0, 0), StatusView::Complete);
        assert_eq!(view_of(true, 2, 3), StatusView::MayBeIncomplete);
        for (answered, owed) in [(3, 3), (2, 3), (0, 0)] {
            assert_eq!(
                view_of(false, answered, owed),
                StatusView::MayBeIncomplete,
                "{answered} of {owed}"
            );
        }
    }
}
