//! `meta/member_inbox` on the console's request door: what one member was
//! sent and has not finished, as the caller the door bound to the request is
//! shown it. The door serves it per mob: the launch mob, or a mob hosted
//! beside it that the request names. The member is one of that mob, or of a
//! mob a member of that mob made (a nested mob), named by its mob and its
//! name there; a nested mob is read only while it is loaded, and the read
//! loads none.
//!
//! The read is the mob's own ([`meerkat_mob::MobHandle::member_inbox_seen_by`]).
//! This module states the caller's sight for it and spells the answer.
//!
//! The sight comes from the caller's access view and from nothing the
//! request carries:
//!
//! - a member the caller may not view is hidden: asked for, it is answered
//!   as a name no member holds, and as a sender its rows and counts are left
//!   out;
//! - the caller is said to be shown every member only when no member can be
//!   kept from it, whoever the mob holds now or later. Every other caller
//!   reads an answer that says it may be incomplete, on every read, with no
//!   count and no name of anything left out.
//!
//! The answer is spelled as the mob's inbox read is on the wire: five parts
//! (`queued`, `waiting`, `running`, `delivered`, `ended`), each observed
//! with its rows, not observed with its cause, or hidden; and counts per
//! sender. No row holds the content of a message, and no field holds a
//! total.

use std::collections::BTreeMap;

use meerkat_core::Observed;
use meerkat_mob::{
    AgentIdentity, MemberInboxCompleteness, MemberInboxInput, MemberInboxRead, MemberInboxSender,
    MemberInboxSight, MemberInboxUnread,
};
use serde::Serialize;

use crate::access::AccessView;

/// How many of the most recently ended inputs the door reads for a caller
/// who is shown every member. Any other caller reads that part hidden.
pub(super) const ENDED_TAIL: usize = 16;

/// The sight of the caller the door bound to a request, over the members of
/// the mob the request's member sits in.
pub(super) struct ViewerSight<'a> {
    view: Option<&'a AccessView>,
    /// Whether the view is one of a mob nested under the request's mob,
    /// which is asked about a member by its mob and its name there.
    nested: bool,
}

impl<'a> ViewerSight<'a> {
    /// The sight of the caller whose access view is `view`, over the members
    /// of the mob the request is served for. A request with no view has no
    /// caller to state a sight for: it is shown no member.
    pub(super) fn of(view: Option<&'a AccessView>) -> Self {
        Self {
            view,
            nested: false,
        }
    }

    /// The sight of the caller whose access view of a mob nested under the
    /// request's mob is `view`, over the members of that nested mob.
    pub(super) fn of_a_nested_mob(view: Option<&'a AccessView>) -> Self {
        Self { view, nested: true }
    }
}

impl MemberInboxSight for ViewerSight<'_> {
    fn hides(&self, member: &AgentIdentity, _labels: &BTreeMap<String, String>) -> bool {
        let Some(view) = self.view else {
            return true;
        };
        // A caller no member can be kept from is kept from none, whatever
        // name the door can give the member: the sight never hides a member
        // while it says it shows every one.
        if no_member_can_be_kept_from(view) {
            return false;
        }
        // The view judges the member by its own records of it (its labels,
        // its lineage, who it is private to), primed from the roster before
        // any method arm runs. A view of the request's mob is asked by the
        // member's name, a view of a nested mob by the member's mob and
        // name.
        if self.nested {
            view.nested_member(member.as_str())
                .is_none_or(|named| kept_from(view, &named))
        } else {
            kept_from(view, member.as_str())
        }
    }

    fn shows_every_member(&self) -> bool {
        self.view.is_some_and(no_member_can_be_kept_from)
    }
}

/// Whether the member `asked` names is kept from the caller of `view`. The
/// caller may not view it; or the view's records do not hold it and the
/// console keeps the caller apart from other people. A member seated since
/// the records were read names no owner there, so the rule that keeps a
/// member private to a person cannot speak for it yet: such a caller is
/// shown it only once the records hold it. A named administrator, and the
/// one operator of a console that identifies nobody, are kept from no
/// member for that reason.
fn kept_from(view: &AccessView, asked: &str) -> bool {
    !view.can_view_agent(asked)
        || (view.kept_apart_from_other_people() && !view.knows_own_agent(asked))
}

/// Whether no member can be kept from the caller of `view`, whoever the mob
/// holds: a named administrator, whom neither the rules nor the rule that
/// keeps a member private to a person keep out of any member. Every other
/// caller can be kept out of some member (by a rule, or because the member
/// is private to another person), whether or not such a member exists now.
fn no_member_can_be_kept_from(view: &AccessView) -> bool {
    view.is_admin()
}

/// One line for a request that named a member its caller is not shown, or
/// that no member holds. It carries no name and says nothing of which of
/// the two it was.
pub(super) fn note_member_not_answered() {
    tracing::debug!(
        target: "meta::console",
        "member inbox: the request names no member its caller is answered for"
    );
}

/// Why the read of a nested mob's member gave no answer.
#[derive(Debug)]
pub(super) enum NestedMemberUnread<'a> {
    /// No member is answered: the mob is not loaded, or holds no member of
    /// that name. `spelled` is the member as the caller spelled it.
    NoMember { spelled: &'a str },
    /// The read failed, in these words.
    Failed(String),
}

/// Read the inbox of a member of the mob `nested_mob`, nested under the
/// request's mob, as the caller whose view of that mob is `view` is shown
/// it. `identity` names the member as the door spells a member of a nested
/// mob, by its mob and its name there. `named_by_two_values` says the
/// caller gave the name alone beside the mob: an answer that names the
/// member then spells the name alone, as the caller did.
///
/// The door's reading of the request found the member for this caller
/// before this runs. Between that reading and this read the mob may stop
/// being loaded and the member may leave it. The mob is asked for by the
/// mob set's own record of what it manages now, which loads nothing: a
/// mob that is not loaded, like a name the mob does not hold, is no
/// member.
pub(super) async fn of_a_nested_member<'a>(
    mobs: Option<&meerkat_mob_mcp::MobMcpState>,
    view: Option<&AccessView>,
    nested_mob: &str,
    identity: &'a str,
    named_by_two_values: bool,
) -> Result<MemberInbox, NestedMemberUnread<'a>> {
    let name = crate::console_member_ref::nested_member_name(identity, nested_mob);
    let spelled = match (name, named_by_two_values) {
        (Some(name), true) => name,
        _ => identity,
    };
    let (Some(name), Some(mobs)) = (name, mobs) else {
        return Err(NestedMemberUnread::NoMember { spelled });
    };
    let handle = Box::pin(mobs.handle_if_managed(&meerkat_mob::MobId::from(nested_mob)))
        .await
        .map_err(|err| NestedMemberUnread::Failed(err.to_string()))?;
    // A mob that is not loaded is not loaded for this read.
    let Some(handle) = handle else {
        return Err(NestedMemberUnread::NoMember { spelled });
    };
    let sight = ViewerSight::of_a_nested_mob(view);
    match handle
        .member_inbox_seen_by(
            &sight,
            &crate::member_comms_id::mob_member_id(name),
            ENDED_TAIL,
        )
        .await
    {
        Ok(read) => MemberInbox::of(nested_mob, &read)
            .map_err(|refusal| NestedMemberUnread::Failed(refusal.to_owned())),
        Err(meerkat_mob::MobError::MemberNotFound(_)) => {
            Err(NestedMemberUnread::NoMember { spelled })
        }
        Err(err) => Err(NestedMemberUnread::Failed(err.to_string())),
    }
}

/// One member's inbox as one caller is shown it.
#[derive(Debug, Serialize)]
pub(super) struct MemberInbox {
    mob_id: String,
    agent_identity: String,
    completeness: Completeness,
    queued: Part<Vec<QueuedRow>>,
    waiting: Part<Vec<InputRow>>,
    running: Part<Vec<InputRow>>,
    delivered: Part<Vec<DeliveredRow>>,
    ended: Part<Vec<InputRow>>,
    /// The senders seen in the parts that were read, each with its counts.
    /// Left out of the answer when none of `queued`, `waiting` and `running`
    /// was read: an absent list is not an empty one.
    #[serde(skip_serializing_if = "Option::is_none")]
    senders: Option<Vec<SenderRow>>,
}

/// A part of the answer: read, not read for a cause, or not said to this
/// caller.
type Part<T> = Observed<T, &'static str>;

/// Whether the answer may leave something out because of who asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Completeness {
    Complete,
    MayBeIncomplete,
}

/// Who sent a row.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Sender {
    /// A member of the same mob.
    Member { agent_identity: String },
    /// A comms peer that is no member of the mob.
    Peer {
        peer_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    /// No peer sent it: an operator's input, a flow step, an external event
    /// or the system's own.
    NoPeer,
    /// The record no longer says who sent it.
    NotKnown,
}

#[derive(Debug, Serialize)]
struct QueuedRow {
    from: Sender,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_at: Option<String>,
}

#[derive(Debug, Serialize)]
struct InputRow {
    input_id: String,
    from: Sender,
    phase: meerkat_runtime::InputLifecycleState,
    admitted_at: String,
    updated_at: String,
    /// The session's number of this input among all it admitted. Absent for
    /// a caller who is not shown every member.
    #[serde(skip_serializing_if = "Option::is_none")]
    admission_sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<meerkat_runtime::InputTerminalOutcome>,
}

#[derive(Debug, Serialize)]
struct DeliveredRow {
    from: Sender,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    interaction_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivered_at: Option<String>,
    outcome: DeliveredOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_id: Option<String>,
}

/// How an item left the comms queue.
#[derive(Debug, Serialize)]
#[serde(tag = "by", rename_all = "snake_case")]
enum DeliveredOutcome {
    /// The runtime's admission answered it.
    Runtime {
        answer: meerkat_core::interaction::PeerIngressTerminalOutcomeKind,
    },
    /// It was handed to the control consumer; no runtime admission stands
    /// behind it.
    Control,
    /// An outcome this build does not name.
    NotKnown,
}

/// One sender's counts. Each is a part: a count of a reading that was not
/// made says so with its cause and is never a number.
#[derive(Debug, Serialize)]
struct SenderRow {
    from: Sender,
    queued: Part<usize>,
    waiting: Part<usize>,
    running: Part<usize>,
    /// How many of this sender's hand-offs the queue keeps a row of now. No
    /// count of what the sender ever sent.
    delivered_kept: Part<usize>,
}

/// The word for why a part was not read. A cause this build does not name
/// is still "not read": never an empty part.
fn unread_word(cause: MemberInboxUnread) -> &'static str {
    match cause {
        MemberInboxUnread::MemberNotBuilt => "member_not_built",
        MemberInboxUnread::NoCommsRuntime => "no_comms_runtime",
        MemberInboxUnread::CommsReadFailed => "comms_read_failed",
        MemberInboxUnread::NoRuntimeAdapter => "no_runtime_adapter",
        MemberInboxUnread::RuntimeReadFailed => "runtime_read_failed",
        _ => "not_read",
    }
}

/// The refusal for a part of the mob's read whose state this build does not
/// name. One text for every part, so that the refusal says nothing of which
/// part it was.
const UNNAMED_PART_STATE: &str = "a part of the read is in a state this build does not name";

/// A part of the mob's read as a part of the answer: its three states kept.
/// A part in a state this build does not name refuses the answer whole: it
/// is never written as hidden or as not read in its place.
fn part<T, R>(
    read: &Observed<T, MemberInboxUnread>,
    value: impl FnOnce(&T) -> R,
) -> Result<Part<R>, &'static str> {
    Ok(match read {
        Observed::Observed { value: read } => Observed::Observed { value: value(read) },
        Observed::NotObserved { cause } => Observed::NotObserved {
            cause: unread_word(*cause),
        },
        Observed::Hidden => Observed::Hidden,
        _ => return Err(UNNAMED_PART_STATE),
    })
}

fn rows<T, R>(
    read: &Observed<Vec<T>, MemberInboxUnread>,
    row: impl Fn(&T) -> R,
) -> Result<Part<Vec<R>>, &'static str> {
    part(read, |rows| rows.iter().map(row).collect())
}

/// A wall clock as text. `None` for a clock that cannot be written as a
/// date (before the epoch, or beyond the calendar): it is left out, never
/// replaced by another instant.
fn clock(at: meerkat_core::time_compat::SystemTime) -> Option<String> {
    let since_epoch = at
        .duration_since(meerkat_core::time_compat::SystemTime::UNIX_EPOCH)
        .ok()?;
    let millis = i64::try_from(since_epoch.as_millis()).ok()?;
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis).map(date)
}

fn date(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn kind_word(kind: meerkat_core::PeerIngressKind) -> &'static str {
    use meerkat_core::PeerIngressKind as Kind;
    match kind {
        Kind::Message => "message",
        Kind::Request => "request",
        Kind::Response => "response",
        Kind::Ack => "ack",
        Kind::PlainEvent => "plain_event",
    }
}

impl Sender {
    fn of(sender: Option<&MemberInboxSender>) -> Self {
        match sender {
            Some(MemberInboxSender::Member(member)) => Self::Member {
                agent_identity: member.as_str().to_string(),
            },
            Some(MemberInboxSender::Peer {
                peer_id,
                display_name,
            }) => Self::Peer {
                peer_id: peer_id.0.to_string(),
                display_name: display_name.clone(),
            },
            Some(MemberInboxSender::NoPeer) => Self::NoPeer,
            // No sender on the record, or a kind this build does not name.
            _ => Self::NotKnown,
        }
    }
}

impl InputRow {
    fn of(row: &MemberInboxInput) -> Self {
        Self {
            input_id: row.input_id.to_string(),
            from: Sender::of(row.sender.as_ref()),
            phase: row.phase,
            admitted_at: date(row.created_at),
            updated_at: date(row.updated_at),
            admission_sequence: row.admission_sequence,
            outcome: row.terminal_outcome.clone(),
        }
    }
}

impl MemberInbox {
    /// The answer for `read`, a read of a member of the mob `mob_id`, or
    /// the refusal text when a part of the read is in a state this build
    /// does not name.
    pub(super) fn of(mob_id: &str, read: &MemberInboxRead) -> Result<Self, &'static str> {
        use meerkat_core::PeerIngressDeliveredOutcome as Outcome;
        Ok(Self {
            mob_id: mob_id.to_string(),
            agent_identity: read.member.as_str().to_string(),
            completeness: match read.completeness {
                MemberInboxCompleteness::Complete => Completeness::Complete,
                // Said from who asked alone; a word this build does not name
                // is never read as complete.
                _ => Completeness::MayBeIncomplete,
            },
            queued: rows(&read.arriving, |row| QueuedRow {
                from: Sender::of(Some(&row.sender)),
                kind: kind_word(row.kind),
                interaction_id: row.interaction_id.map(|id| id.0.to_string()),
                queued_at: row.enqueued_at.and_then(clock),
            })?,
            waiting: rows(&read.waiting, InputRow::of)?,
            running: rows(&read.running, InputRow::of)?,
            delivered: rows(&read.delivered, |row| DeliveredRow {
                from: Sender::of(Some(&row.sender)),
                kind: kind_word(row.kind),
                interaction_id: row.interaction_id.map(|id| id.0.to_string()),
                queued_at: clock(row.enqueued_at),
                delivered_at: clock(row.delivered_at),
                outcome: match row.outcome {
                    Outcome::Runtime(answer) => DeliveredOutcome::Runtime { answer },
                    Outcome::VolatileHandedOff => DeliveredOutcome::Control,
                    _ => DeliveredOutcome::NotKnown,
                },
                input_id: row.runtime_input_id.as_ref().map(ToString::to_string),
            })?,
            ended: rows(&read.ended_tail, InputRow::of)?,
            // The senders are the ones seen in the parts that were read. With
            // none of the three read there is no list to give: it is left
            // out, never given empty.
            senders: (read.arriving.value().is_some()
                || read.waiting.value().is_some()
                || read.running.value().is_some())
            .then(|| {
                read.senders
                    .iter()
                    .map(|counts| {
                        Ok(SenderRow {
                            from: Sender::of(Some(&counts.sender)),
                            queued: part(&counts.arriving, |count| *count)?,
                            waiting: part(&counts.waiting, |count| *count)?,
                            running: part(&counts.running, |count| *count)?,
                            delivered_kept: part(&counts.delivered_kept, |kept| *kept)?,
                        })
                    })
                    .collect::<Result<Vec<_>, &'static str>>()
            })
            .transpose()?,
        })
    }
}
