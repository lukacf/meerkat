//! The wire form of one member's inbox read.
//!
//! [`member_inbox_result`] writes a [`MemberInboxRead`] as the
//! `mob/member_inbox` answer. It decides nothing: what the caller is shown
//! was decided by the read. Every part keeps its three states (observed, not
//! observed with its cause, hidden), a sender's count for a part is said in
//! that part's state, an inbox that was not read names no senders, no row
//! holds content, and the answer holds no total.

use meerkat_contracts::{
    MobMemberInboxResult, WireMemberInboxCompleteness, WireMemberInboxCountPart,
    WireMemberInboxDeliveredOutcome, WireMemberInboxDeliveredPart, WireMemberInboxDeliveredRow,
    WireMemberInboxInputOutcome, WireMemberInboxInputRow, WireMemberInboxInputsPart,
    WireMemberInboxItemKind, WireMemberInboxQueuedPart, WireMemberInboxQueuedRow,
    WireMemberInboxSender, WireMemberInboxSenderCounts, WireMemberInboxUnreadCause,
};
use meerkat_core::time_compat::SystemTime;
use meerkat_core::{Observed, PeerIngressDeliveredOutcome, PeerIngressKind};
use meerkat_mob::{
    MemberInboxArriving, MemberInboxCompleteness, MemberInboxDelivered, MemberInboxInput,
    MemberInboxRead, MemberInboxSender, MemberInboxUnread, MobId,
};

/// How many of the most recently ended inputs `mob/member_inbox` reads when
/// the request names no number.
pub const MEMBER_INBOX_DEFAULT_ENDED_TAIL: usize = 16;

/// Write `read`, the inbox of a member of mob `mob_id`, as the
/// `mob/member_inbox` answer.
///
/// # Errors
///
/// When a word the runtime owns (an input's phase, how an input ended, the
/// runtime's answer to a hand-off) does not have the form the answer carries
/// it in. The answer is then refused whole: no row is left out or renamed.
pub fn member_inbox_result(
    mob_id: &MobId,
    read: &MemberInboxRead,
) -> Result<MobMemberInboxResult, String> {
    Ok(MobMemberInboxResult {
        mob_id: mob_id.as_str().to_owned(),
        agent_identity: read.member.as_str().to_owned(),
        completeness: match read.completeness {
            MemberInboxCompleteness::Complete => WireMemberInboxCompleteness::Complete,
            // Any other word of the read, one this build does not name
            // included, is not "complete".
            _ => WireMemberInboxCompleteness::MayBeIncomplete,
        },
        queued: match &read.arriving {
            Observed::Observed { value } => WireMemberInboxQueuedPart::Observed {
                value: value.iter().map(queued_row).collect(),
            },
            Observed::NotObserved { cause } => WireMemberInboxQueuedPart::NotObserved {
                cause: unread_cause(*cause),
            },
            Observed::Hidden => WireMemberInboxQueuedPart::Hidden,
        },
        waiting: inputs_part(&read.waiting)?,
        running: inputs_part(&read.running)?,
        delivered: match &read.delivered {
            Observed::Observed { value } => WireMemberInboxDeliveredPart::Observed {
                value: value
                    .iter()
                    .map(delivered_row)
                    .collect::<Result<Vec<_>, _>>()?,
            },
            Observed::NotObserved { cause } => WireMemberInboxDeliveredPart::NotObserved {
                cause: unread_cause(*cause),
            },
            Observed::Hidden => WireMemberInboxDeliveredPart::Hidden,
        },
        ended: inputs_part(&read.ended_tail)?,
        senders: senders(read),
    })
}

/// The senders of `read` with their counts, or `None` when neither the
/// queue nor the ledger was read: no sender could be seen then, and an
/// absent list is not an empty one. An empty list says senders were looked
/// for and none was seen.
///
/// A sender's count for a part is said in that part's own state: a number
/// only where the part was observed, the part's cause where it was not
/// read, hidden where it is hidden. An unread part is never counted as 0.
fn senders(read: &MemberInboxRead) -> Option<Vec<WireMemberInboxSenderCounts>> {
    if !(is_observed(&read.arriving) || is_observed(&read.waiting) || is_observed(&read.running)) {
        return None;
    }
    Some(
        read.senders
            .iter()
            .map(|counts| WireMemberInboxSenderCounts {
                from: sender(Some(&counts.sender)),
                queued: count_part(&counted_in(&read.arriving, counts.arriving)),
                waiting: count_part(&counted_in(&read.waiting, counts.waiting)),
                running: count_part(&counted_in(&read.running, counts.running)),
                delivered_kept: count_part(&counts.delivered_kept),
            })
            .collect(),
    )
}

fn is_observed<T>(part: &Observed<T, MemberInboxUnread>) -> bool {
    matches!(part, Observed::Observed { .. })
}

/// A sender's tally for a part, in the state of that part: the number where
/// the part was observed, and the part's own state, without a number, where
/// it was not. The tally of an unread part is 0 because nothing was counted;
/// that 0 is dropped here.
fn counted_in<T>(
    part: &Observed<T, MemberInboxUnread>,
    tally: usize,
) -> Observed<usize, MemberInboxUnread> {
    match part {
        Observed::Observed { .. } => Observed::Observed { value: tally },
        Observed::NotObserved { cause } => Observed::NotObserved { cause: *cause },
        Observed::Hidden => Observed::Hidden,
    }
}

fn count_part(count: &Observed<usize, MemberInboxUnread>) -> WireMemberInboxCountPart {
    match count {
        Observed::Observed { value } => WireMemberInboxCountPart::Observed {
            value: u64::try_from(*value).unwrap_or(u64::MAX),
        },
        Observed::NotObserved { cause } => WireMemberInboxCountPart::NotObserved {
            cause: unread_cause(*cause),
        },
        Observed::Hidden => WireMemberInboxCountPart::Hidden,
    }
}

fn unread_cause(cause: MemberInboxUnread) -> WireMemberInboxUnreadCause {
    match cause {
        MemberInboxUnread::MemberNotBuilt => WireMemberInboxUnreadCause::MemberNotBuilt,
        MemberInboxUnread::NoCommsRuntime => WireMemberInboxUnreadCause::NoCommsRuntime,
        MemberInboxUnread::CommsReadFailed => WireMemberInboxUnreadCause::CommsReadFailed,
        MemberInboxUnread::NoRuntimeAdapter => WireMemberInboxUnreadCause::NoRuntimeAdapter,
        MemberInboxUnread::RuntimeReadFailed => WireMemberInboxUnreadCause::RuntimeReadFailed,
        // A cause this build does not name: still not read, never empty.
        _ => WireMemberInboxUnreadCause::NotRead,
    }
}

fn sender(sender: Option<&MemberInboxSender>) -> WireMemberInboxSender {
    match sender {
        Some(MemberInboxSender::Member(member)) => WireMemberInboxSender::Member {
            agent_identity: member.as_str().to_owned(),
        },
        Some(MemberInboxSender::Peer {
            peer_id,
            display_name,
        }) => WireMemberInboxSender::Peer {
            peer_id: peer_id.0.to_string(),
            display_name: display_name.clone(),
        },
        Some(MemberInboxSender::NoPeer) => WireMemberInboxSender::NoPeer,
        // No sender on the record, or a kind this build does not name.
        _ => WireMemberInboxSender::NotKnown,
    }
}

fn item_kind(kind: PeerIngressKind) -> WireMemberInboxItemKind {
    match kind {
        PeerIngressKind::Message => WireMemberInboxItemKind::Message,
        PeerIngressKind::Request => WireMemberInboxItemKind::Request,
        PeerIngressKind::Response => WireMemberInboxItemKind::Response,
        PeerIngressKind::Ack => WireMemberInboxItemKind::Ack,
        PeerIngressKind::PlainEvent => WireMemberInboxItemKind::PlainEvent,
    }
}

/// A wall clock as text (RFC 3339, UTC, milliseconds). `None` for a clock
/// that cannot be written as a date (before the epoch, or beyond the
/// calendar): it is left out, never replaced by another instant.
fn queue_clock(at: SystemTime) -> Option<String> {
    let since_epoch = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let millis = i64::try_from(since_epoch.as_millis()).ok()?;
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis).map(ledger_clock)
}

fn ledger_clock(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The word a value of the runtime's writes for itself.
fn own_word<T: serde::Serialize>(value: &T, what: &str) -> Result<String, String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => Ok(word),
        Ok(other) => Err(format!("{what} is not written as one word: {other}")),
        Err(error) => Err(format!("{what} could not be written: {error}")),
    }
}

fn queued_row(row: &MemberInboxArriving) -> WireMemberInboxQueuedRow {
    WireMemberInboxQueuedRow {
        from: sender(Some(&row.sender)),
        kind: item_kind(row.kind),
        interaction_id: row.interaction_id.map(|id| id.0.to_string()),
        queued_at: row.enqueued_at.and_then(queue_clock),
    }
}

fn input_row(row: &MemberInboxInput) -> Result<WireMemberInboxInputRow, String> {
    let outcome = match &row.terminal_outcome {
        None => None,
        Some(outcome) => match serde_json::to_value(outcome) {
            Ok(serde_json::Value::Object(mut members)) => match members.remove("outcome_type") {
                Some(serde_json::Value::String(outcome_type)) => {
                    Some(WireMemberInboxInputOutcome {
                        outcome_type,
                        detail: members.into_iter().collect(),
                    })
                }
                _ => return Err("an input's outcome names no outcome type".to_owned()),
            },
            Ok(other) => return Err(format!("an input's outcome is not an object: {other}")),
            Err(error) => return Err(format!("an input's outcome could not be written: {error}")),
        },
    };
    Ok(WireMemberInboxInputRow {
        input_id: row.input_id.to_string(),
        from: sender(row.sender.as_ref()),
        phase: own_word(&row.phase, "an input's phase")?,
        admitted_at: ledger_clock(row.created_at),
        updated_at: ledger_clock(row.updated_at),
        admission_sequence: row.admission_sequence,
        outcome,
    })
}

fn inputs_part(
    part: &Observed<Vec<MemberInboxInput>, MemberInboxUnread>,
) -> Result<WireMemberInboxInputsPart, String> {
    Ok(match part {
        Observed::Observed { value } => WireMemberInboxInputsPart::Observed {
            value: value.iter().map(input_row).collect::<Result<Vec<_>, _>>()?,
        },
        Observed::NotObserved { cause } => WireMemberInboxInputsPart::NotObserved {
            cause: unread_cause(*cause),
        },
        Observed::Hidden => WireMemberInboxInputsPart::Hidden,
    })
}

fn delivered_row(row: &MemberInboxDelivered) -> Result<WireMemberInboxDeliveredRow, String> {
    Ok(WireMemberInboxDeliveredRow {
        from: sender(Some(&row.sender)),
        kind: item_kind(row.kind),
        interaction_id: row.interaction_id.map(|id| id.0.to_string()),
        queued_at: queue_clock(row.enqueued_at),
        delivered_at: queue_clock(row.delivered_at),
        outcome: match &row.outcome {
            PeerIngressDeliveredOutcome::Runtime(answer) => {
                WireMemberInboxDeliveredOutcome::Runtime {
                    answer: own_word(answer, "the runtime's answer to a hand-off")?,
                }
            }
            PeerIngressDeliveredOutcome::VolatileHandedOff => {
                WireMemberInboxDeliveredOutcome::Control
            }
            // An outcome this build does not name.
            _ => WireMemberInboxDeliveredOutcome::NotKnown,
        },
        input_id: row.runtime_input_id.as_ref().map(ToString::to_string),
    })
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    type Rows = Observed<Vec<u8>, MemberInboxUnread>;

    fn written(count: &Observed<usize, MemberInboxUnread>) -> serde_json::Value {
        match serde_json::to_value(count_part(count)) {
            Ok(value) => value,
            Err(error) => panic!("a count part serializes: {error}"),
        }
    }

    /// A sender's count is a number only for a part that was observed. For
    /// a part that was not read it is that part's cause, for a hidden part
    /// it is hidden, and in neither does the answer hold a number: the
    /// tally a sender has for an unread part is 0 because nothing was
    /// counted, and that 0 is never said.
    #[test]
    fn a_senders_count_takes_its_parts_state_and_an_unread_part_gives_no_number() {
        let observed: Rows = Observed::Observed { value: vec![1] };
        let unread: Rows = Observed::NotObserved {
            cause: MemberInboxUnread::NoRuntimeAdapter,
        };
        let hidden: Rows = Observed::Hidden;

        assert_eq!(
            written(&counted_in(&observed, 3)),
            serde_json::json!({"state": "observed", "value": 3})
        );
        // An observed part in which the sender has nothing: a said zero.
        assert_eq!(
            written(&counted_in(&observed, 0)),
            serde_json::json!({"state": "observed", "value": 0})
        );
        for tally in [0, 3] {
            assert_eq!(
                written(&counted_in(&unread, tally)),
                serde_json::json!({"state": "not_observed", "cause": "no_runtime_adapter"}),
                "an unread part gives no number, whatever the tally holds"
            );
            assert_eq!(
                written(&counted_in(&hidden, tally)),
                serde_json::json!({"state": "hidden"}),
                "a hidden part gives no number, whatever the tally holds"
            );
        }
    }

    /// A count the read itself says in a state is written in that state.
    #[test]
    fn a_count_said_in_a_state_is_written_in_that_state() {
        assert_eq!(
            written(&Observed::Observed { value: 2 }),
            serde_json::json!({"state": "observed", "value": 2})
        );
        assert_eq!(
            written(&Observed::NotObserved {
                cause: MemberInboxUnread::CommsReadFailed
            }),
            serde_json::json!({"state": "not_observed", "cause": "comms_read_failed"})
        );
        assert_eq!(
            written(&Observed::Hidden),
            serde_json::json!({"state": "hidden"})
        );
    }
}
