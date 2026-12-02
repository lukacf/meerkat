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

/// The refusal for a part of the read whose state this build does not name.
/// One text for every part, so that the refusal says nothing of which part
/// it was.
pub(crate) const UNNAMED_PART_STATE: &str =
    "a part of the read is in a state this build does not name";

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
/// it in, or when a part of the read is in a state this build does not
/// name. The answer is then refused whole: no row is left out or renamed,
/// and no part is written as hidden or as unread in its place.
pub fn member_inbox_result(
    mob_id: &MobId,
    read: &MemberInboxRead,
) -> Result<MobMemberInboxResult, String> {
    // The parts are written in the answer's own order, so the first word
    // that has no wire form is the one the refusal names.
    let completeness = match read.completeness {
        MemberInboxCompleteness::Complete => WireMemberInboxCompleteness::Complete,
        // Any other word of the read, one this build does not name
        // included, is not "complete".
        _ => WireMemberInboxCompleteness::MayBeIncomplete,
    };
    let queued = match &read.arriving {
        Observed::Observed { value } => WireMemberInboxQueuedPart::Observed {
            value: value.iter().map(queued_row).collect(),
        },
        Observed::NotObserved { cause } => WireMemberInboxQueuedPart::NotObserved {
            cause: unread_cause(*cause),
        },
        Observed::Hidden => WireMemberInboxQueuedPart::Hidden,
        _ => return Err(UNNAMED_PART_STATE.to_owned()),
    };
    let waiting = inputs_part(&read.waiting)?;
    let running = inputs_part(&read.running)?;
    let delivered = match &read.delivered {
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
        _ => return Err(UNNAMED_PART_STATE.to_owned()),
    };
    let ended = inputs_part(&read.ended_tail)?;
    Ok(MobMemberInboxResult::new(
        mob_id.as_str().to_owned(),
        read.member.as_str().to_owned(),
        completeness,
        queued,
        waiting,
        running,
        delivered,
        ended,
        senders(read)?,
    ))
}

/// The senders of `read` with their counts, or `None` when neither the
/// queue nor the ledger was read: no sender could be seen then, and an
/// absent list is not an empty one. An empty list says senders were looked
/// for and none was seen.
///
/// A sender's count for a part is written in the state the read says it
/// in: a number only where the part was observed, the part's cause where it
/// was not read, hidden where it is hidden. An unread part is never counted
/// as 0, and a count in a state this build does not name refuses the
/// answer whole.
fn senders(read: &MemberInboxRead) -> Result<Option<Vec<WireMemberInboxSenderCounts>>, String> {
    if !(is_observed(&read.arriving) || is_observed(&read.waiting) || is_observed(&read.running)) {
        return Ok(None);
    }
    read.senders
        .iter()
        .map(|counts| {
            let queued = count_part(&counts.arriving)?;
            let waiting = count_part(&counts.waiting)?;
            let running = count_part(&counts.running)?;
            let delivered_kept = count_part(&counts.delivered_kept)?;
            Ok(WireMemberInboxSenderCounts::new(
                sender(Some(&counts.sender)),
                queued,
                waiting,
                running,
                delivered_kept,
            ))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(Some)
}

fn is_observed<T>(part: &Observed<T, MemberInboxUnread>) -> bool {
    matches!(part, Observed::Observed { .. })
}

fn count_part(
    count: &Observed<usize, MemberInboxUnread>,
) -> Result<WireMemberInboxCountPart, String> {
    Ok(match count {
        Observed::Observed { value } => WireMemberInboxCountPart::Observed {
            value: u64::try_from(*value).unwrap_or(u64::MAX),
        },
        Observed::NotObserved { cause } => WireMemberInboxCountPart::NotObserved {
            cause: unread_cause(*cause),
        },
        Observed::Hidden => WireMemberInboxCountPart::Hidden,
        _ => return Err(UNNAMED_PART_STATE.to_owned()),
    })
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
    let interaction_id = row.interaction_id.map(|id| id.0.to_string());
    let queued_at = row.enqueued_at.and_then(queue_clock);
    WireMemberInboxQueuedRow::new(
        sender(Some(&row.sender)),
        item_kind(row.kind),
        interaction_id,
        queued_at,
    )
}

fn input_row(row: &MemberInboxInput) -> Result<WireMemberInboxInputRow, String> {
    let outcome = match &row.terminal_outcome {
        None => None,
        Some(outcome) => match serde_json::to_value(outcome) {
            Ok(serde_json::Value::Object(mut members)) => match members.remove("outcome_type") {
                Some(serde_json::Value::String(outcome_type)) => Some(
                    WireMemberInboxInputOutcome::new(outcome_type, members.into_iter().collect()),
                ),
                _ => return Err("an input's outcome names no outcome type".to_owned()),
            },
            Ok(other) => return Err(format!("an input's outcome is not an object: {other}")),
            Err(error) => return Err(format!("an input's outcome could not be written: {error}")),
        },
    };
    let phase = own_word(&row.phase, "an input's phase")?;
    let admitted_at = ledger_clock(row.created_at);
    let updated_at = ledger_clock(row.updated_at);
    Ok(WireMemberInboxInputRow::new(
        row.input_id.to_string(),
        sender(row.sender.as_ref()),
        phase,
        admitted_at,
        updated_at,
        row.admission_sequence,
        outcome,
    ))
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
        _ => return Err(UNNAMED_PART_STATE.to_owned()),
    })
}

fn delivered_row(row: &MemberInboxDelivered) -> Result<WireMemberInboxDeliveredRow, String> {
    let interaction_id = row.interaction_id.map(|id| id.0.to_string());
    let queued_at = queue_clock(row.enqueued_at);
    let delivered_at = queue_clock(row.delivered_at);
    let outcome = match &row.outcome {
        PeerIngressDeliveredOutcome::Runtime(answer) => WireMemberInboxDeliveredOutcome::Runtime {
            answer: own_word(answer, "the runtime's answer to a hand-off")?,
        },
        PeerIngressDeliveredOutcome::VolatileHandedOff => WireMemberInboxDeliveredOutcome::Control,
        // An outcome this build does not name.
        _ => WireMemberInboxDeliveredOutcome::NotKnown,
    };
    let input_id = row.runtime_input_id.as_ref().map(ToString::to_string);
    Ok(WireMemberInboxDeliveredRow::new(
        sender(Some(&row.sender)),
        item_kind(row.kind),
        interaction_id,
        queued_at,
        delivered_at,
        outcome,
        input_id,
    ))
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

    fn written(count: &Observed<usize, MemberInboxUnread>) -> serde_json::Value {
        let part = match count_part(count) {
            Ok(part) => part,
            Err(refusal) => panic!("a count part of a named state is written: {refusal}"),
        };
        match serde_json::to_value(part) {
            Ok(value) => value,
            Err(error) => panic!("a count part serializes: {error}"),
        }
    }

    /// A sender's count is written in the state the read says it in: a
    /// number only where it was observed (a zero included), the cause where
    /// the part was not read, hidden where it is hidden. Neither of the two
    /// other states holds a number.
    #[test]
    fn a_senders_count_is_written_in_its_state_and_an_unread_one_gives_no_number() {
        assert_eq!(
            written(&Observed::Observed { value: 2 }),
            serde_json::json!({"state": "observed", "value": 2})
        );
        assert_eq!(
            written(&Observed::Observed { value: 0 }),
            serde_json::json!({"state": "observed", "value": 0})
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
