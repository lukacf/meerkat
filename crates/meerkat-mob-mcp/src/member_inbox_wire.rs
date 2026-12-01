//! The wire form of one member's inbox read.
//!
//! [`member_inbox_result`] writes a [`MemberInboxRead`] as the
//! `mob/member_inbox` answer. It decides nothing: what the caller is shown
//! was decided by the read. Every part keeps its three states (observed, not
//! observed with its cause, hidden), no row holds content, and the answer
//! holds no total.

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
    MemberInboxRead, MemberInboxSender, MemberInboxSenderCounts, MemberInboxUnread, MobId,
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
        senders: read.senders.iter().map(sender_counts).collect(),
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

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn sender_counts(counts: &MemberInboxSenderCounts) -> WireMemberInboxSenderCounts {
    WireMemberInboxSenderCounts {
        from: sender(Some(&counts.sender)),
        queued: count(counts.arriving),
        waiting: count(counts.waiting),
        running: count(counts.running),
        delivered_kept: match &counts.delivered_kept {
            Observed::Observed { value } => WireMemberInboxCountPart::Observed {
                value: count(*value),
            },
            Observed::NotObserved { cause } => WireMemberInboxCountPart::NotObserved {
                cause: unread_cause(*cause),
            },
            Observed::Hidden => WireMemberInboxCountPart::Hidden,
        },
    }
}
