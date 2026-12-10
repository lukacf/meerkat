//! One member's inbox, read for a caller.
//!
//! What a member was sent has two owners, and this read joins them for one
//! member without recording or deciding anything:
//!
//! - the member's comms queue holds an item from its arrival until the
//!   runtime takes it (`arriving`), and keeps the most recent items it handed
//!   off, each sender's in that sender's own bounded list, with the sender,
//!   both clocks and the outcome (`delivered`);
//! - the member's runtime input ledger holds every admitted input with its
//!   lifecycle phase, its clocks and how it ended (`inputs`).
//!
//! No row holds content. A sender is named by the member it is, where the
//! roster holds a member with the sender's comms peer id.
//!
//! The caller's sight is the host's member tool audience
//! ([`MobHandle::members_hidden_from`]), asked with the caller the host bound
//! to the call, never with a name the call carries:
//!
//! - a member the audience hides from the caller is answered exactly as a
//!   member the mob does not hold;
//! - a row whose sender the audience hides from the caller is left out, and
//!   so is its count; no total counts it;
//! - a caller who is not entitled to every member
//!   ([`MemberToolAudience::shows_every_member_to`]) is shown what is queued,
//!   waiting and running now of the senders it is shown, row by row in the
//!   order of the backlog, with those counts, and nothing else. In
//!   particular it is told nothing that can move with a sender, or a person,
//!   it is not shown:
//!   - nothing of what the queue keeps of its hand-offs: the queue keeps
//!     rows for a bounded number of senders, so whether it keeps anything of
//!     a shown sender depends on how many other senders handed off since;
//!   - no ended input: the ledger's ended tail is one tail over all senders;
//!   - no admission sequence: the session numbers its admitted inputs with
//!     one counter over every sender, so the number of a shown row counts
//!     the inputs of senders the caller is not shown. A shown row's place in
//!     the answer's list is its order among the rows the caller is shown;
//!   - no input that no peer sent (an operator's, a flow step, an external
//!     event, the system's own), no peer that is no member, and no peer
//!     lifecycle notice: the audience answers for members, and was not
//!     asked about who or what those come from.
//!
//!   However much, and however many, senders the caller is not shown send,
//!   and whatever anybody who is no member sends, the read says the same of
//!   the same shown items. What there is to show can still depend on other
//!   senders, because the member has one queue and one run order: a full
//!   queue refuses a shown sender's item, and a shown input waits behind
//!   the inputs before it. The read adds no number, name or clock to that;
//! - whether the answer may be incomplete is said from the caller's
//!   entitlement alone, never from whether something was left out: a caller
//!   who is not entitled to every member is told so on every read, with no
//!   count and no name.
//!
//! # What one input answers and what it replaced
//!
//! [`MobHandle::member_input_cause`] reads, for one input of a member, the
//! delivery its message says it answers, the inputs that ended superseded by
//! it (a sender's latest word on a topic ends the same sender's earlier
//! unread one that way) and the input that took its own place. It is the
//! runtime's read of the same facts
//! ([`SessionInputsRead::cause_of`](meerkat_runtime::session_inputs::SessionInputsRead::cause_of))
//! computed over the rows the inbox read shows the same caller, and over no
//! other row:
//!
//! - an input the caller is not shown (its sender is hidden from the caller,
//!   or it is a row the inbox read leaves out for this caller) is answered
//!   exactly as an id the member's session holds no row of;
//! - what an input replaced is named only among the rows the caller is
//!   shown, and is hidden, on every answer, from a caller who is not entitled
//!   to every member: the replaced inputs are ended ones, and the ledger's
//!   ended tail is one tail over all senders.
//!
//! [`MemberToolAudience::shows_every_member_to`]: super::MemberToolAudience::shows_every_member_to

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use meerkat_core::Observed;
use meerkat_core::comms::PeerId;
use meerkat_core::interaction::{InteractionId, PeerInputClass};
use meerkat_core::lifecycle::InputId;
use meerkat_core::service::SessionServiceCommsExt as _;
use meerkat_core::time_compat::SystemTime;
use meerkat_core::{
    PeerIngressDeliveredOutcome, PeerIngressDeliveredSnapshot, PeerIngressInboxSnapshot,
    PeerIngressKind,
};
use meerkat_runtime::input::InputOrigin;
use meerkat_runtime::session_inputs::{
    SESSION_INPUTS_ENDED_TAIL_MAX, SessionInputRow, SessionInputsRead,
};
use meerkat_runtime::{InputLifecycleState, InputTerminalOutcome};

use super::MobHandle;
use crate::error::MobError;
use crate::ids::AgentIdentity;

/// Who sent a row of a member's inbox.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum MemberInboxSender {
    /// A member of the same mob: the roster holds it with the sender's comms
    /// peer id.
    Member(AgentIdentity),
    /// A comms peer that is no member of this mob. Named only to a caller
    /// entitled to every member.
    Peer {
        peer_id: PeerId,
        /// The display name fixed at ingress. Not an identity.
        display_name: Option<String>,
    },
    /// The row names no sending peer: a plain external event, an operator's
    /// input, a flow step or the system's own. Shown only to a caller
    /// entitled to every member.
    NoPeer,
}

/// Why a part of a member's inbox was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberInboxUnread {
    /// The member has no session: it is not built.
    MemberNotBuilt,
    /// The member's session has no comms runtime this host can read.
    NoCommsRuntime,
    /// The comms runtime refused the read.
    CommsReadFailed,
    /// The mob has no runtime adapter: the input ledger is not readable here.
    NoRuntimeAdapter,
    /// The runtime refused the read.
    RuntimeReadFailed,
}

/// An item the member's comms queue holds: arrived, not yet taken by the
/// runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInboxArriving {
    /// The id the arrival is known by on every side: the envelope's id for
    /// an item from a peer.
    pub interaction_id: Option<InteractionId>,
    pub sender: MemberInboxSender,
    pub kind: PeerIngressKind,
    pub class: PeerInputClass,
    /// When the queue admitted the item. `None` where the queue's reading
    /// held no clock for it.
    pub enqueued_at: Option<SystemTime>,
}

/// An item the member's comms queue handed off, among the most recent ones
/// of its sender.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInboxDelivered {
    pub interaction_id: Option<InteractionId>,
    pub sender: MemberInboxSender,
    pub kind: PeerIngressKind,
    pub class: PeerInputClass,
    pub enqueued_at: SystemTime,
    pub delivered_at: SystemTime,
    /// How the item left the queue.
    pub outcome: PeerIngressDeliveredOutcome,
    /// The runtime input the item became: the row of `inputs` with this id,
    /// while the ledger holds it.
    pub runtime_input_id: Option<InputId>,
}

/// One admitted input of the member, as its runtime's ledger holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInboxInput {
    pub input_id: InputId,
    /// Who sent it. For an input whose origin the ledger no longer holds,
    /// the sender is taken from the queue's delivered row of the same input
    /// where one is still kept; otherwise it is not known, and the row is
    /// shown without one only to a caller entitled to every member.
    pub sender: Option<MemberInboxSender>,
    pub phase: InputLifecycleState,
    /// The input's number in the session's admission order, where the
    /// machine gave it one. The session numbers every admitted input with
    /// one counter, whoever sent it, so the number is said only to a caller
    /// entitled to every member: `None` for any other caller, whose rows
    /// stand in the answer's list in their order among the rows it is shown.
    pub admission_sequence: Option<u64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub terminal_outcome: Option<InputTerminalOutcome>,
}

/// What one sender has with the member now, counted over the rows this
/// answer shows.
///
/// Each count says how it was read: the number when its reading was made
/// (the comms queue for `arriving`, the runtime's ledger for `waiting` and
/// `running`), or why not. A count of a reading that was not made is never
/// a number: nothing here says zero for what was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInboxSenderCounts {
    pub sender: MemberInboxSender,
    /// Items of this sender the comms queue holds now.
    pub arriving: Observed<usize, MemberInboxUnread>,
    /// Admitted inputs of this sender that wait for a run.
    pub waiting: Observed<usize, MemberInboxUnread>,
    /// Admitted inputs of this sender a run has taken.
    pub running: Observed<usize, MemberInboxUnread>,
    /// How many of this sender's hand-offs the queue keeps a row of now: the
    /// sender's rows in [`MemberInboxRead::delivered`], at most the queue's
    /// bound for one sender and none once the queue keeps nothing of the
    /// sender. It is no count of what the sender ever sent. Hidden from a
    /// caller who is not entitled to every member, on every answer: whether
    /// the queue keeps anything of a sender can move with other senders.
    pub delivered_kept: Observed<usize, MemberInboxUnread>,
}

#[cfg(any(test, feature = "test-support"))]
impl MemberInboxSenderCounts {
    /// One sender's counts, each in the state given, for a row of another
    /// crate that writes a read out and has to hold a sender: the type is
    /// non-exhaustive, so such a row cannot build one itself. Test support
    /// only: a read's own counts come from [`MobHandle::member_inbox`].
    pub fn for_test(
        sender: MemberInboxSender,
        arriving: Observed<usize, MemberInboxUnread>,
        waiting: Observed<usize, MemberInboxUnread>,
        running: Observed<usize, MemberInboxUnread>,
        delivered_kept: Observed<usize, MemberInboxUnread>,
    ) -> Self {
        Self {
            sender,
            arriving,
            waiting,
            running,
            delivered_kept,
        }
    }
}

/// Whether the answer may leave something out because of who asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberInboxCompleteness {
    /// The caller is entitled to every member: nothing is left out for who
    /// asked.
    Complete,
    /// The caller is not entitled to every member. The answer may leave rows
    /// and counts out; it does not say whether it does.
    MayBeIncomplete,
}

/// One member's inbox, as one caller is shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInboxRead {
    pub member: AgentIdentity,
    /// Said from the caller's entitlement alone.
    pub completeness: MemberInboxCompleteness,
    /// The comms queue's items that the runtime has not taken yet.
    pub arriving: Observed<Vec<MemberInboxArriving>, MemberInboxUnread>,
    /// The hand-offs the comms queue keeps, oldest first: each sender's most
    /// recent ones, for the senders the queue keeps rows of. Hidden from a
    /// caller who is not entitled to every member, on every answer: the
    /// queue keeps rows for a bounded number of senders, so a row here can
    /// move with what another sender does.
    pub delivered: Observed<Vec<MemberInboxDelivered>, MemberInboxUnread>,
    /// The admitted inputs that wait for a run, in the machine's backlog
    /// order.
    pub waiting: Observed<Vec<MemberInboxInput>, MemberInboxUnread>,
    /// The admitted inputs a run has taken and not consumed yet.
    pub running: Observed<Vec<MemberInboxInput>, MemberInboxUnread>,
    /// The inputs that ended most recently, oldest first. Hidden from a
    /// caller who is not entitled to every member, on every answer: the
    /// tail is one tail over all senders.
    pub ended_tail: Observed<Vec<MemberInboxInput>, MemberInboxUnread>,
    /// Counts per sender the caller is shown, ordered by sender. A sender the
    /// caller is not shown has no entry, and no entry counts its items. For
    /// a caller who is not entitled to every member only a sender with an
    /// item queued, waiting or running has an entry. The list names the
    /// senders seen in the parts that were read: a sender whose items are
    /// all in a part that was not read has no entry, and that part says
    /// that it was not read.
    pub senders: Vec<MemberInboxSenderCounts>,
}

/// The inputs one input replaced, among the rows a caller is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInputReplaced {
    /// The inputs that ended superseded by the asked one, oldest end first.
    pub inputs: Vec<InputId>,
    /// Whether `inputs` is the whole answer: `false` when the member's
    /// ledger holds ended inputs beyond the ones this read took, among which
    /// an input the asked one replaced may be. An empty `inputs` then means
    /// "not known", not "none".
    pub complete: bool,
}

/// What one input a caller is shown answers and what it replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInputCauseShown {
    /// The delivery the input's message says it answers, by the id its
    /// sender signed. `None` for an input that names none, and once the
    /// ledger no longer holds the input itself.
    pub answers: Option<InteractionId>,
    /// The inputs that ended superseded by this one, among the rows the
    /// caller is shown. Hidden from a caller who is not entitled to every
    /// member, on every answer: the replaced inputs are ended ones, and the
    /// ledger's ended tail is one tail over all senders.
    pub replaces: Observed<MemberInputReplaced, MemberInboxUnread>,
    /// The input that took this one's place, when this one ended superseded:
    /// the asked row's own recorded outcome.
    pub replaced_by: Option<InputId>,
}

#[cfg(any(test, feature = "test-support"))]
impl MemberInputCauseShown {
    /// A cause with the facts given, for a row of another crate that writes
    /// a read out and has to hold one: the type is non-exhaustive, so such a
    /// row cannot build it itself. `replaces` is the replaced inputs with
    /// whether they are the whole answer, or `None` for an answer that hides
    /// them. Test support only: a read's own cause comes from
    /// [`MobHandle::member_input_cause`].
    pub fn for_test(
        answers: Option<InteractionId>,
        replaces: Option<(Vec<InputId>, bool)>,
        replaced_by: Option<InputId>,
    ) -> Self {
        Self {
            answers,
            replaces: match replaces {
                Some((inputs, complete)) => Observed::Observed {
                    value: MemberInputReplaced { inputs, complete },
                },
                None => Observed::Hidden,
            },
            replaced_by,
        }
    }
}

/// What one input of a member answers and what it replaced, as one caller is
/// shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberInputCause {
    pub member: AgentIdentity,
    /// The input asked about.
    pub input_id: InputId,
    /// Said from the caller's entitlement alone.
    pub completeness: MemberInboxCompleteness,
    /// The cause, where the ledger was read. A read that holds no row of the
    /// input among the rows the caller is shown says `None`: an input of a
    /// sender the caller is not shown, an input the inbox read leaves out
    /// for this caller and an id the session holds no row of all read so,
    /// and nothing tells them apart.
    pub cause: Observed<Option<MemberInputCauseShown>, MemberInboxUnread>,
}

/// The caller's sight of the senders of one read.
struct SenderSight {
    by_peer: BTreeMap<PeerId, AgentIdentity>,
    hidden: BTreeSet<AgentIdentity>,
    entitled_to_all: bool,
}

impl SenderSight {
    /// The sender of an item from peer `peer_id`, when the caller is shown
    /// it. A peer that is no member of the mob is shown only to a caller
    /// entitled to every member: the audience answers for members, and what
    /// it would say of such a peer is not known.
    fn peer(&self, peer_id: PeerId, display_name: Option<String>) -> Option<MemberInboxSender> {
        match self.by_peer.get(&peer_id) {
            Some(member) if self.hidden.contains(member) => None,
            Some(member) => Some(MemberInboxSender::Member(member.clone())),
            None if self.entitled_to_all => Some(MemberInboxSender::Peer {
                peer_id,
                display_name,
            }),
            None => None,
        }
    }

    fn queue_sender(
        &self,
        class: PeerInputClass,
        peer_id: Option<PeerId>,
        display_name: Option<&meerkat_core::comms::PeerName>,
    ) -> Option<MemberInboxSender> {
        // A lifecycle notice is about another peer of the member (one that
        // was added, retired or unwired), whoever carried it. What the
        // audience says of that peer is not read here, so such a row is
        // shown only to a caller entitled to every member.
        if !self.entitled_to_all
            && matches!(
                class,
                PeerInputClass::PeerLifecycleAdded
                    | PeerInputClass::PeerLifecycleRetired
                    | PeerInputClass::PeerLifecycleUnwired
            )
        {
            return None;
        }
        match peer_id {
            Some(peer_id) => self.peer(peer_id, display_name.map(|name| name.as_str().to_string())),
            // An item no peer sent (a plain external event) comes from
            // somebody the audience was not asked about: shown only to a
            // caller entitled to every member.
            None => self.entitled_to_all.then_some(MemberInboxSender::NoPeer),
        }
    }

    /// Whether the caller is shown a ledger row, and its sender where one is
    /// known.
    fn input_sight(
        &self,
        row: &SessionInputRow,
        sender_by_input: &BTreeMap<uuid::Uuid, MemberInboxSender>,
    ) -> InputSight {
        // A row whose sender is not known is shown, without one, only to a
        // caller entitled to every member.
        let without_sender = if self.entitled_to_all {
            InputSight::Shown(None)
        } else {
            InputSight::LeftOut
        };
        match row.origin.as_ref() {
            Some(InputOrigin::Peer {
                peer_id,
                display_identity,
                ..
            }) => match peer_id.parse::<uuid::Uuid>() {
                Ok(peer_id) => match self.peer(PeerId(peer_id), display_identity.clone()) {
                    Some(sender) => InputSight::Shown(Some(sender)),
                    // A peer the caller is not shown: the row is left out.
                    None => InputSight::LeftOut,
                },
                // A peer id the ledger holds in a form this read cannot
                // name.
                Err(_) => without_sender,
            },
            // An input no peer sent: an operator's, a flow step, an external
            // event, the system's own, and an origin this read does not
            // know. Who or what it comes from is nobody the audience was
            // asked about, so it is shown only to a caller entitled to every
            // member.
            Some(_) if self.entitled_to_all => InputSight::Shown(Some(MemberInboxSender::NoPeer)),
            Some(_) => InputSight::LeftOut,
            // The ledger no longer holds the origin: the queue's delivered
            // row of the same input says who sent it, where the caller is
            // shown that row.
            None => match sender_by_input.get(&row.input_id.0) {
                Some(sender) => InputSight::Shown(Some(sender.clone())),
                None => without_sender,
            },
        }
    }
}

/// Whether a caller is shown a ledger row.
enum InputSight {
    /// The row is left out of the caller's answer.
    LeftOut,
    /// The row is shown, with its sender where one is known.
    Shown(Option<MemberInboxSender>),
}

/// One sender's counts while an answer is put together.
#[derive(Default)]
struct SenderTally {
    arriving: usize,
    waiting: usize,
    running: usize,
    /// The rows the queue keeps of the sender. Counted only for a caller
    /// entitled to every member.
    delivered_kept: usize,
}

type SenderCounts = BTreeMap<MemberInboxSender, SenderTally>;

/// The counts of `sender`, created at zero on first use.
fn count_for<'a>(counts: &'a mut SenderCounts, sender: &MemberInboxSender) -> &'a mut SenderTally {
    counts.entry(sender.clone()).or_default()
}

/// What the caller is shown of the member's queue.
struct ShownQueue {
    arriving: Vec<MemberInboxArriving>,
    delivered: Vec<MemberInboxDelivered>,
    /// The sender of each runtime input a shown delivered row names.
    sender_by_input: BTreeMap<uuid::Uuid, MemberInboxSender>,
}

/// The rows of `queue` the caller is shown, and their counts.
///
/// Every caller is shown the queued items of the senders it sees. What the
/// queue keeps of its hand-offs is read only for a caller entitled to every
/// member: the queue keeps rows for a bounded number of senders, so whether
/// it keeps anything of a sender can depend on other senders, and nothing of
/// it, no row and no number, is taken for any other caller.
fn shown_queue(
    sight: &SenderSight,
    queue: &PeerIngressInboxSnapshot,
    counts: &mut SenderCounts,
) -> ShownQueue {
    let mut arriving = Vec::new();
    for entry in &queue.queue.queued_entries {
        let Some(sender) = sight.queue_sender(
            entry.class,
            entry.canonical_peer_id,
            entry.display_name.as_ref(),
        ) else {
            continue;
        };
        let counts = count_for(counts, &sender);
        counts.arriving = counts.arriving.saturating_add(1);
        arriving.push(MemberInboxArriving {
            interaction_id: entry.interaction_id,
            sender,
            kind: entry.kind,
            class: entry.class,
            enqueued_at: queue.enqueued_at(entry.raw_item_id),
        });
    }

    let mut delivered = Vec::new();
    let mut sender_by_input = BTreeMap::new();
    if sight.entitled_to_all {
        let mut show = |row: &PeerIngressDeliveredSnapshot| {
            let Some(sender) =
                sight.queue_sender(row.class, row.canonical_peer_id, row.display_name.as_ref())
            else {
                return;
            };
            if let Some(input_id) = row.runtime_input_id.as_ref() {
                sender_by_input.insert(input_id.0, sender.clone());
            }
            delivered.push(MemberInboxDelivered {
                interaction_id: row.interaction_id,
                sender,
                kind: row.kind,
                class: row.class,
                enqueued_at: row.enqueued_at,
                delivered_at: row.delivered_at,
                outcome: row.outcome,
                runtime_input_id: row.runtime_input_id.clone(),
            });
        };
        for kept in &queue.delivered_by_sender {
            let Some(sender) = sight.peer(
                kept.canonical_peer_id,
                kept.display_name
                    .as_ref()
                    .map(|name| name.as_str().to_string()),
            ) else {
                continue;
            };
            count_for(counts, &sender).delivered_kept = kept.recent.len();
            kept.recent.iter().for_each(&mut show);
        }
        queue
            .recent_delivered_without_sender
            .iter()
            .for_each(&mut show);
        queue.recent_delivered_lifecycle.iter().for_each(&mut show);
    }
    // Oldest hand-off first. The sort is stable, and the rows before it
    // stand in an order that depends on the shown rows alone.
    delivered.sort_by_key(|row| row.delivered_at);

    ShownQueue {
        arriving,
        delivered,
        sender_by_input,
    }
}

/// The ledger rows one read took: every row that has not ended, and, for a
/// caller entitled to every member, the ledger's tail of ended rows. The
/// tail is one tail over all senders, so it is not read for any other
/// caller.
#[derive(Default)]
struct LedgerRows {
    waiting: Vec<SessionInputRow>,
    running: Vec<SessionInputRow>,
    ended: Vec<SessionInputRow>,
}

/// The ledger rows a caller is shown.
struct ShownInputs {
    waiting: Vec<MemberInboxInput>,
    running: Vec<MemberInboxInput>,
    ended_tail: Vec<MemberInboxInput>,
}

/// The rows of `ledger` the caller is shown, and their counts.
fn shown_inputs(
    sight: &SenderSight,
    ledger: LedgerRows,
    sender_by_input: &BTreeMap<uuid::Uuid, MemberInboxSender>,
    ended_tail: usize,
    counts: &mut SenderCounts,
) -> ShownInputs {
    let shown = |rows: Vec<SessionInputRow>| -> Vec<MemberInboxInput> {
        rows.into_iter()
            .filter_map(|row| {
                let InputSight::Shown(sender) = sight.input_sight(&row, sender_by_input) else {
                    return None;
                };
                Some(MemberInboxInput {
                    input_id: row.input_id,
                    sender,
                    phase: row.phase,
                    // The session's one counter over every sender's inputs:
                    // said only to a caller entitled to every member. The
                    // rows keep the ledger's order, which is their order
                    // among the rows the caller is shown.
                    admission_sequence: row.admission_sequence.filter(|_| sight.entitled_to_all),
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                    terminal_outcome: row.terminal_outcome,
                })
            })
            .collect()
    };
    let waiting = shown(ledger.waiting);
    let running = shown(ledger.running);
    let mut ended = shown(ledger.ended);
    // Oldest end first; the tail is the most recent ones of the shown rows.
    ended.sort_by_key(|row| (row.updated_at, row.input_id.0));
    let beyond = ended
        .len()
        .saturating_sub(ended_tail.min(SESSION_INPUTS_ENDED_TAIL_MAX));
    let ended_tail = ended.split_off(beyond);

    for row in &waiting {
        if let Some(sender) = row.sender.as_ref() {
            let counts = count_for(counts, sender);
            counts.waiting = counts.waiting.saturating_add(1);
        }
    }
    for row in &running {
        if let Some(sender) = row.sender.as_ref() {
            let counts = count_for(counts, sender);
            counts.running = counts.running.saturating_add(1);
        }
    }
    ShownInputs {
        waiting,
        running,
        ended_tail,
    }
}

/// A part of the answer whose bound is shared between senders: read for a
/// caller entitled to every member, hidden from any other caller whatever
/// was read and whether it was read.
fn history<T>(
    sight: &SenderSight,
    rows: Result<Vec<T>, MemberInboxUnread>,
) -> Observed<Vec<T>, MemberInboxUnread> {
    if !sight.entitled_to_all {
        return Observed::Hidden;
    }
    match rows {
        Ok(value) => Observed::Observed { value },
        Err(cause) => Observed::NotObserved { cause },
    }
}

/// The answer for one caller, from what the two owners gave.
///
/// For a caller who is not entitled to every member the delivered rows and
/// the ended inputs read hidden whatever was read, and whether it was read:
/// that answer depends on who asked and on nothing else.
fn join_inbox(
    member: &AgentIdentity,
    sight: &SenderSight,
    queue: Result<ShownQueue, MemberInboxUnread>,
    ledger: Result<LedgerRows, MemberInboxUnread>,
    ended_tail: usize,
    mut counts: SenderCounts,
) -> MemberInboxRead {
    // How many rows the queue keeps of a sender is said as the delivered
    // rows are: hidden from a caller not entitled to every member, and with
    // the cause where the queue could not be read.
    let queue_unread = queue.as_ref().err().copied();
    let ledger_unread = ledger.as_ref().err().copied();
    // A count of a reading that was not made is that reading's cause, never
    // a number.
    let counted = |unread: Option<MemberInboxUnread>, count: usize| match unread {
        Some(cause) => Observed::NotObserved { cause },
        None => Observed::Observed { value: count },
    };
    let delivered_kept = |kept: usize| {
        if !sight.entitled_to_all {
            Observed::Hidden
        } else if let Some(cause) = queue_unread {
            Observed::NotObserved { cause }
        } else {
            Observed::Observed { value: kept }
        }
    };
    let (arriving, delivered, sender_by_input) = match queue {
        Err(cause) => (
            Observed::NotObserved { cause },
            history(sight, Err(cause)),
            BTreeMap::new(),
        ),
        Ok(shown) => (
            Observed::Observed {
                value: shown.arriving,
            },
            history(sight, Ok(shown.delivered)),
            shown.sender_by_input,
        ),
    };
    let (waiting, running, ended_tail) = match ledger {
        Err(cause) => (
            Observed::NotObserved { cause },
            Observed::NotObserved { cause },
            history(sight, Err(cause)),
        ),
        Ok(ledger) => {
            let shown = shown_inputs(sight, ledger, &sender_by_input, ended_tail, &mut counts);
            (
                Observed::Observed {
                    value: shown.waiting,
                },
                Observed::Observed {
                    value: shown.running,
                },
                history(sight, Ok(shown.ended_tail)),
            )
        }
    };
    // A row with no sending peer is no sender's: it has no count of its own.
    counts.remove(&MemberInboxSender::NoPeer);

    MemberInboxRead {
        member: member.clone(),
        completeness: if sight.entitled_to_all {
            MemberInboxCompleteness::Complete
        } else {
            MemberInboxCompleteness::MayBeIncomplete
        },
        arriving,
        delivered,
        waiting,
        running,
        ended_tail,
        senders: counts
            .into_iter()
            .map(|(sender, tally)| MemberInboxSenderCounts {
                sender,
                arriving: counted(queue_unread, tally.arriving),
                waiting: counted(ledger_unread, tally.waiting),
                running: counted(ledger_unread, tally.running),
                delivered_kept: delivered_kept(tally.delivered_kept),
            })
            .collect(),
    }
}

/// The ledger rows of `session_id` for one read: every row that has not
/// ended, and the ledger's tail of ended rows for a caller entitled to
/// every member. For any other caller the tail is not read at all.
async fn read_ledger(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    session_id: &meerkat_core::types::SessionId,
    entitled_to_all: bool,
    ended_tail: usize,
) -> Result<LedgerRows, MemberInboxUnread> {
    let read = read_session_inputs(adapter, session_id, entitled_to_all, ended_tail).await?;
    Ok(LedgerRows {
        waiting: read.waiting,
        running: read.running,
        ended: read.ended_tail,
    })
}

/// The runtime's read of `session_id`'s inputs for one caller: every row
/// that has not ended, and `ended_tail` ended rows for a caller entitled to
/// every member. For any other caller the tail is not read at all.
async fn read_session_inputs(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    session_id: &meerkat_core::types::SessionId,
    entitled_to_all: bool,
    ended_tail: usize,
) -> Result<SessionInputsRead, MemberInboxUnread> {
    use meerkat_runtime::SessionServiceRuntimeExt as _;

    adapter
        .list_session_inputs(session_id, if entitled_to_all { ended_tail } else { 0 })
        .await
        .map_err(|_| MemberInboxUnread::RuntimeReadFailed)
}

/// What the input `input_id` replaced and what took its place, as the viewer
/// of `sight` is shown it, from one read of the ledger: `None` when no row
/// the viewer is shown has that id.
fn shown_cause(
    sight: &SenderSight,
    read: SessionInputsRead,
    input_id: &InputId,
) -> Option<(
    Observed<MemberInputReplaced, MemberInboxUnread>,
    Option<InputId>,
)> {
    let complete = read.ended_beyond_tail == 0;
    let source = read.source;
    // The ended tail is one tail over all senders: a caller who is not
    // entitled to every member is shown no ended row, whatever was read.
    let ended = if sight.entitled_to_all {
        read.ended_tail
    } else {
        Vec::new()
    };
    // The rows the inbox read shows this caller. The queue's delivered rows
    // name a sender only to a caller entitled to every member, who is shown
    // a row without a sender as well: no sender is taken from them here.
    let no_queue_rows = BTreeMap::new();
    let shown: Vec<SessionInputRow> = read
        .waiting
        .into_iter()
        .chain(read.running)
        .chain(ended)
        .filter(|row| matches!(sight.input_sight(row, &no_queue_rows), InputSight::Shown(_)))
        .collect();
    // The runtime's own rule, over the shown rows and over no other row.
    let cause = SessionInputsRead::from_rows(source, shown, SESSION_INPUTS_ENDED_TAIL_MAX)
        .cause_of(input_id)?;
    let replaces = if sight.entitled_to_all {
        Observed::Observed {
            value: MemberInputReplaced {
                inputs: cause.replaces,
                complete,
            },
        }
    } else {
        // Said from who asked alone: the replaced inputs are ended ones.
        Observed::Hidden
    };
    Some((replaces, cause.replaced_by))
}

/// A viewer's sight of a mob's members for one inbox read, as the host
/// decides it.
///
/// The member tool audience answers for a member of the mob that asks. A
/// host also reads a member's inbox for a viewer that is no member: a person
/// its console signed in, say. For such a viewer the host states the sight
/// itself, from its own access state for the viewer it bound to the call.
/// Nothing in it comes from the call's parameters.
pub trait MemberInboxSight: Send + Sync {
    /// Whether `member`, with the labels on its roster row, is hidden from
    /// the viewer. A hidden member is answered exactly as a member the mob
    /// does not hold, and a row or a count of a hidden sender is left out.
    fn hides(&self, member: &AgentIdentity, labels: &BTreeMap<String, String>) -> bool;

    /// Whether the viewer is entitled to see every member of the mob,
    /// whoever they are or will be. It depends on the viewer alone, never on
    /// which members the mob holds. Answers no unless the host says
    /// otherwise, so the read says that it may be incomplete.
    ///
    /// A sight that answers yes hides no member: that is the contract a
    /// host keeps. The read takes both answers as they are given and does
    /// not check one against the other, since a word of the answer that
    /// moved with whether a hidden member exists would tell a viewer so. A
    /// sight that broke it would have the read call an answer complete that
    /// leaves a hidden sender's rows out, and show history whose bounds are
    /// shared with that sender.
    fn shows_every_member(&self) -> bool {
        false
    }
}

/// The sight a host states, laid over the mob's members: each as its
/// identity, the labels on its roster row and its comms peer id.
fn sight_stated_over<'a>(
    members: impl Iterator<
        Item = (
            &'a AgentIdentity,
            &'a BTreeMap<String, String>,
            Option<PeerId>,
        ),
    >,
    sight: &dyn MemberInboxSight,
) -> SenderSight {
    let mut by_peer = BTreeMap::new();
    let mut hidden = BTreeSet::new();
    for (member, labels, peer_id) in members {
        if let Some(peer_id) = peer_id {
            by_peer.insert(peer_id, member.clone());
        }
        if sight.hides(member, labels) {
            hidden.insert(member.clone());
        }
    }
    SenderSight {
        by_peer,
        hidden,
        entitled_to_all: sight.shows_every_member(),
    }
}

impl MobHandle {
    /// Read member `member`'s inbox as the viewer of `sight` is shown it.
    ///
    /// The same read as [`Self::member_inbox`], for a viewer the host states
    /// the sight of itself: a member `sight` hides, and a member the mob
    /// does not hold, both answer [`MobError::MemberNotFound`]; the rows and
    /// counts of hidden senders are left out; and a viewer that is not
    /// entitled to every member is shown what is queued, waiting and running
    /// of the senders it is shown, and nothing else.
    pub async fn member_inbox_seen_by(
        &self,
        sight: &dyn MemberInboxSight,
        member: &AgentIdentity,
        ended_tail: usize,
    ) -> Result<MemberInboxRead, MobError> {
        let sight = self.stated_sender_sight(sight, member).await?;
        Ok(self.read_member_inbox(member, &sight, ended_tail).await)
    }

    /// The sight a host states, for a read of `member`: a member `sight`
    /// hides, and a member the mob does not hold, both answer
    /// [`MobError::MemberNotFound`], before anything of the member is read.
    async fn stated_sender_sight(
        &self,
        sight: &dyn MemberInboxSight,
        member: &AgentIdentity,
    ) -> Result<SenderSight, MobError> {
        let roster = self.roster().await;
        // A member the sight hides, and a member the mob does not hold,
        // answer the same, before anything of the member is read.
        match roster.get(member) {
            Some(entry) if !sight.hides(member, &entry.labels) => {}
            _ => return Err(MobError::MemberNotFound(member.clone())),
        }
        Ok(sight_stated_over(
            roster
                .list()
                .map(|entry| (&entry.agent_identity, &entry.labels, entry.peer_id())),
            sight,
        ))
    }

    /// Read member `member`'s inbox as `caller` is shown it: the items its
    /// comms queue holds, its runtime's waiting and running inputs, and
    /// counts per sender; and, for a caller entitled to every member, the
    /// queue's recent hand-offs per sender and the `ended_tail` most
    /// recently ended inputs.
    ///
    /// `caller` is the member the call was made for, as the host bound it:
    /// `None` for a call made by no member of this mob. A member the host's
    /// member tool audience hides from the caller, and a member the mob does
    /// not hold, both answer [`MobError::MemberNotFound`].
    ///
    /// The read sends nothing, admits nothing and wakes nobody.
    pub async fn member_inbox(
        &self,
        caller: Option<&AgentIdentity>,
        member: &AgentIdentity,
        ended_tail: usize,
    ) -> Result<MemberInboxRead, MobError> {
        let sight = self.caller_sender_sight(caller, member).await?;
        Ok(self.read_member_inbox(member, &sight, ended_tail).await)
    }

    /// The sight of `caller`, as the host's member tool audience gives it,
    /// for a read of `member`: a member the audience hides from the caller,
    /// and a member the mob does not hold, both answer
    /// [`MobError::MemberNotFound`], before anything of the member is read.
    async fn caller_sender_sight(
        &self,
        caller: Option<&AgentIdentity>,
        member: &AgentIdentity,
    ) -> Result<SenderSight, MobError> {
        let roster = self.roster().await;
        if roster.get(member).is_none()
            || !self
                .members_hidden_from(caller, std::slice::from_ref(member))
                .await
                .is_empty()
        {
            return Err(MobError::MemberNotFound(member.clone()));
        }

        let entitled_to_all = match self.member_tool_audience.as_ref() {
            None => true,
            Some(audience) => audience.shows_every_member_to(
                &self.definition().id,
                caller,
                caller.and_then(|caller| roster.get(caller).map(|entry| &entry.labels)),
            ),
        };
        let mut by_peer = BTreeMap::new();
        let mut members = Vec::new();
        for entry in roster.list() {
            if let Some(peer_id) = entry.peer_id() {
                by_peer.insert(peer_id, entry.agent_identity.clone());
            }
            members.push(entry.agent_identity.clone());
        }
        Ok(SenderSight {
            by_peer,
            hidden: self.members_hidden_from(caller, &members).await,
            entitled_to_all,
        })
    }

    /// What the input `input_id` of member `member` answers and what it
    /// replaced, as `caller` is shown it: the delivery its message says it
    /// answers, the inputs that ended superseded by it and the input that
    /// took its own place.
    ///
    /// `caller` is the member the call was made for, as the host bound it:
    /// `None` for a call made by no member of this mob. The caller's sight
    /// is the one [`Self::member_inbox`] reads with, and the cause is
    /// computed over the rows that read shows the same caller:
    ///
    /// - a member the host's member tool audience hides from the caller,
    ///   and a member the mob does not hold, both answer
    ///   [`MobError::MemberNotFound`];
    /// - an input the caller is not shown, and an id the member's session
    ///   holds no row of, both read `None` in
    ///   [`MemberInputCause::cause`];
    /// - what the input replaced is named only among the rows the caller is
    ///   shown, and is hidden, on every answer, from a caller who is not
    ///   entitled to every member.
    ///
    /// The read sends nothing, admits nothing and wakes nobody.
    pub async fn member_input_cause(
        &self,
        caller: Option<&AgentIdentity>,
        member: &AgentIdentity,
        input_id: &InputId,
    ) -> Result<MemberInputCause, MobError> {
        let sight = self.caller_sender_sight(caller, member).await?;
        Ok(self.read_member_input_cause(member, &sight, input_id).await)
    }

    /// The same read as [`Self::member_input_cause`], for a viewer the host
    /// states the sight of itself, as [`Self::member_inbox_seen_by`] does.
    pub async fn member_input_cause_seen_by(
        &self,
        sight: &dyn MemberInboxSight,
        member: &AgentIdentity,
        input_id: &InputId,
    ) -> Result<MemberInputCause, MobError> {
        let sight = self.stated_sender_sight(sight, member).await?;
        Ok(self.read_member_input_cause(member, &sight, input_id).await)
    }

    /// The cause of one input of `member` for the viewer of `sight`. The
    /// caller has already answered a hidden or absent member.
    async fn read_member_input_cause(
        &self,
        member: &AgentIdentity,
        sight: &SenderSight,
        input_id: &InputId,
    ) -> MemberInputCause {
        let cause = match self.read_shown_cause(member, sight, input_id).await {
            Ok(value) => Observed::Observed { value },
            Err(cause) => Observed::NotObserved { cause },
        };
        MemberInputCause {
            member: member.clone(),
            input_id: input_id.clone(),
            completeness: if sight.entitled_to_all {
                MemberInboxCompleteness::Complete
            } else {
                MemberInboxCompleteness::MayBeIncomplete
            },
            cause,
        }
    }

    /// The ledger's reading of one input of `member`, as the viewer of
    /// `sight` is shown it: `Ok(None)` when no row the viewer is shown has
    /// that id.
    async fn read_shown_cause(
        &self,
        member: &AgentIdentity,
        sight: &SenderSight,
        input_id: &InputId,
    ) -> Result<Option<MemberInputCauseShown>, MemberInboxUnread> {
        use meerkat_runtime::SessionServiceRuntimeExt as _;

        let session_id = self
            .resolve_bridge_session_id(member)
            .await
            .ok_or(MemberInboxUnread::MemberNotBuilt)?;
        #[cfg(feature = "runtime-adapter")]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = self.runtime_adapter.clone();
        #[cfg(not(feature = "runtime-adapter"))]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = None;
        let adapter = adapter.ok_or(MemberInboxUnread::NoRuntimeAdapter)?;

        let read = read_session_inputs(
            &adapter,
            &session_id,
            sight.entitled_to_all,
            SESSION_INPUTS_ENDED_TAIL_MAX,
        )
        .await?;
        let Some((replaces, replaced_by)) = shown_cause(sight, read, input_id) else {
            return Ok(None);
        };
        // The delivery the input's message says it answers: the signed
        // `in_reply_to` of a peer message, read for a row the viewer is
        // shown and for no other.
        let answers = adapter
            .input_state(&session_id, input_id)
            .await
            .map_err(|_| MemberInboxUnread::RuntimeReadFailed)?
            .and_then(|stored| stored.state.persisted_input)
            .and_then(|input| match input {
                meerkat_runtime::input::Input::Peer(peer) => peer.in_reply_to,
                _ => None,
            });
        Ok(Some(MemberInputCauseShown {
            answers,
            replaces,
            replaced_by,
        }))
    }

    /// The two owners' readings of `member`, joined for the viewer of
    /// `sight`. The caller has already answered a hidden or absent member.
    async fn read_member_inbox(
        &self,
        member: &AgentIdentity,
        sight: &SenderSight,
        ended_tail: usize,
    ) -> MemberInboxRead {
        let session_id = self.resolve_bridge_session_id(member).await;
        let queue = match session_id.as_ref() {
            None => Err(MemberInboxUnread::MemberNotBuilt),
            Some(session_id) => match self.session_service.comms_runtime(session_id).await {
                None => Err(MemberInboxUnread::NoCommsRuntime),
                Some(comms) => comms
                    .peer_ingress_inbox_snapshot()
                    .await
                    .map_err(|_| MemberInboxUnread::CommsReadFailed),
            },
        };
        let mut counts = SenderCounts::new();
        let shown = queue.map(|queue| shown_queue(sight, &queue, &mut counts));

        #[cfg(feature = "runtime-adapter")]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = self.runtime_adapter.clone();
        #[cfg(not(feature = "runtime-adapter"))]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = None;
        let ledger = match (session_id.as_ref(), adapter.as_ref()) {
            (None, _) => Err(MemberInboxUnread::MemberNotBuilt),
            (Some(_), None) => Err(MemberInboxUnread::NoRuntimeAdapter),
            (Some(session_id), Some(adapter)) => {
                read_ledger(adapter, session_id, sight.entitled_to_all, ended_tail).await
            }
        };

        join_inbox(member, sight, shown, ledger, ended_tail, counts)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::PeerIngressSenderDelivered;
    use meerkat_core::interaction::PeerIngressTerminalOutcomeKind;
    use std::time::Duration;

    fn delivered_row(sender: PeerId, at_secs: u64) -> PeerIngressDeliveredSnapshot {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + at_secs);
        let mut row = PeerIngressDeliveredSnapshot::new(
            InteractionId(uuid::Uuid::new_v4()),
            PeerInputClass::ActionableMessage,
            PeerIngressKind::Message,
            at,
            at,
            PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Accepted),
        );
        row.interaction_id = Some(InteractionId(uuid::Uuid::new_v4()));
        row.canonical_peer_id = Some(sender);
        row.runtime_input_id = Some(InputId(uuid::Uuid::new_v4()));
        row
    }

    /// What the queue keeps of `sender`: its rows `recent`.
    fn sender_entry(
        sender: PeerId,
        recent: Vec<PeerIngressDeliveredSnapshot>,
    ) -> PeerIngressSenderDelivered {
        let mut entry = PeerIngressSenderDelivered::new(sender);
        entry.recent = recent;
        entry
    }

    /// A ledger row with the next admission sequence: every row a ledger
    /// holds has one, and the counter runs over every sender's inputs.
    fn input_row(
        input_id: InputId,
        phase: InputLifecycleState,
        origin: Option<InputOrigin>,
        updated_secs: i64,
    ) -> SessionInputRow {
        static NEXT_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let sequence = NEXT_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        input_row_admitted(input_id, phase, origin, updated_secs, sequence)
    }

    /// A ledger row admitted as the session's `sequence`-th input.
    fn input_row_admitted(
        input_id: InputId,
        phase: InputLifecycleState,
        origin: Option<InputOrigin>,
        updated_secs: i64,
        sequence: u64,
    ) -> SessionInputRow {
        let base = chrono::DateTime::<chrono::Utc>::from_timestamp(1_800_000_000, 0)
            .expect("a fixed instant");
        let mut row = SessionInputRow::new(input_id, phase, base);
        row.admission_sequence = Some(sequence);
        row.origin = origin;
        row.updated_at = base + chrono::Duration::seconds(updated_secs);
        row.terminal_outcome =
            (phase == InputLifecycleState::Consumed).then_some(InputTerminalOutcome::Consumed);
        row
    }

    fn peer_origin(peer: PeerId) -> Option<InputOrigin> {
        Some(InputOrigin::Peer {
            peer_id: peer.0.to_string(),
            display_identity: None,
            runtime_id: None,
        })
    }

    /// The queue's reading with `by_sender` and `notices` as its delivered
    /// record.
    fn queue_with(
        by_sender: Vec<PeerIngressSenderDelivered>,
        notices: Vec<PeerIngressDeliveredSnapshot>,
    ) -> PeerIngressInboxSnapshot {
        PeerIngressInboxSnapshot::default().with_delivered(Vec::new(), notices, by_sender, 0)
    }

    /// The answer a caller gets from `queue` and `ledger`.
    fn answer(
        sight: &SenderSight,
        queue: &PeerIngressInboxSnapshot,
        ledger: LedgerRows,
        ended_tail: usize,
    ) -> MemberInboxRead {
        let mut counts = SenderCounts::new();
        let shown = shown_queue(sight, queue, &mut counts);
        join_inbox(
            &AgentIdentity::from("receiver"),
            sight,
            Ok(shown),
            Ok(ledger),
            ended_tail,
            counts,
        )
    }

    /// A count whose reading was made.
    fn counted(value: usize) -> Observed<usize, MemberInboxUnread> {
        Observed::Observed { value }
    }

    /// A count of a reading that was not made says so with that reading's
    /// cause and is never a number: with the queue unread, a sender's
    /// waiting input is counted and its queued count reads unread; with the
    /// ledger unread, its queued item is counted and its waiting and running
    /// counts read unread.
    #[test]
    fn a_senders_count_of_a_part_that_was_not_read_is_not_a_number() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let sight = two_sender_sight(seen_peer, kept_peer, true);
        let seen = MemberInboxSender::Member(AgentIdentity::from("seen"));
        let receiver = AgentIdentity::from("receiver");
        let unread = |cause| Observed::<usize, MemberInboxUnread>::NotObserved { cause };

        // The queue could not be read; the ledger holds one waiting input.
        let ledger = LedgerRows {
            running: Vec::new(),
            waiting: vec![input_row(
                InputId(uuid::Uuid::new_v4()),
                InputLifecycleState::Queued,
                peer_origin(seen_peer),
                1,
            )],
            ended: Vec::new(),
        };
        let without_queue = join_inbox(
            &receiver,
            &sight,
            Err(MemberInboxUnread::CommsReadFailed),
            Ok(ledger),
            2,
            SenderCounts::new(),
        );
        assert_eq!(
            without_queue.arriving,
            Observed::NotObserved {
                cause: MemberInboxUnread::CommsReadFailed
            }
        );
        let [counts] = without_queue.senders.as_slice() else {
            panic!("one sender is named: {:?}", without_queue.senders);
        };
        assert_eq!(counts.sender, seen);
        assert_eq!(
            counts.arriving,
            unread(MemberInboxUnread::CommsReadFailed),
            "the queue was not read: its count is not zero"
        );
        assert_eq!(counts.waiting, counted(1));
        assert_eq!(counts.running, counted(0));
        assert_eq!(
            counts.delivered_kept,
            unread(MemberInboxUnread::CommsReadFailed)
        );

        // The ledger could not be read; the queue holds one item.
        let mut tally = SenderCounts::new();
        count_for(&mut tally, &seen).arriving = 1;
        let queue = ShownQueue {
            arriving: vec![MemberInboxArriving {
                interaction_id: None,
                sender: seen.clone(),
                kind: PeerIngressKind::Message,
                class: PeerInputClass::ActionableMessage,
                enqueued_at: None,
            }],
            delivered: Vec::new(),
            sender_by_input: BTreeMap::new(),
        };
        let without_ledger = join_inbox(
            &receiver,
            &sight,
            Ok(queue),
            Err(MemberInboxUnread::RuntimeReadFailed),
            2,
            tally,
        );
        assert_eq!(
            without_ledger.waiting,
            Observed::NotObserved {
                cause: MemberInboxUnread::RuntimeReadFailed
            }
        );
        let [counts] = without_ledger.senders.as_slice() else {
            panic!("one sender is named: {:?}", without_ledger.senders);
        };
        assert_eq!(counts.sender, seen);
        assert_eq!(counts.arriving, counted(1));
        assert_eq!(
            counts.waiting,
            unread(MemberInboxUnread::RuntimeReadFailed),
            "the ledger was not read: its counts are not zero"
        );
        assert_eq!(counts.running, unread(MemberInboxUnread::RuntimeReadFailed));
        assert_eq!(counts.delivered_kept, counted(0));
    }

    /// A caller who is not entitled to every member gets the same answer,
    /// byte for byte, whatever the senders it is not shown did: one of them
    /// sending more than every bound, three hundred of them handing off
    /// before and after the sender it is shown (which costs that sender its
    /// entry in the queue, whose bound is on how many senders have one), and
    /// more waiting, running and ended inputs of theirs than any tail. Its
    /// delivered rows and ended inputs read hidden in both scenes, and it is
    /// told nothing of what the queue keeps of a sender; what is queued,
    /// waiting and running of the shown sender, and those counts, are whole
    /// in both.
    #[test]
    fn a_hidden_senders_rows_beyond_every_bound_change_nothing_a_caller_is_shown() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let seen = AgentIdentity::from("seen");
        let kept = AgentIdentity::from("kept");
        // Three hundred more senders the caller is not shown: half of them
        // members the audience hides, half of them peers that are no member.
        let others = 300;
        let other_peers: Vec<PeerId> = (0..others).map(|_| PeerId(uuid::Uuid::new_v4())).collect();
        let other_member = |index: usize| AgentIdentity::from(format!("other-{index:03}").as_str());
        let sight = |hidden: bool, entitled_to_all: bool| {
            let mut by_peer =
                BTreeMap::from([(seen_peer, seen.clone()), (kept_peer, kept.clone())]);
            let mut hidden_members = BTreeSet::from([kept.clone()]);
            for (index, peer) in other_peers.iter().enumerate().take(others / 2) {
                by_peer.insert(*peer, other_member(index));
                hidden_members.insert(other_member(index));
            }
            SenderSight {
                by_peer,
                hidden: if hidden {
                    hidden_members
                } else {
                    BTreeSet::new()
                },
                entitled_to_all,
            }
        };

        // The seen sender: three hand-offs, the first two ended in the
        // ledger with their origin retired, the third one waiting.
        let seen_rows: Vec<_> = (0..3).map(|at| delivered_row(seen_peer, at)).collect();
        let seen_input = |index: usize| seen_rows[index].runtime_input_id.clone().unwrap();
        let seen_ledger = || LedgerRows {
            waiting: vec![input_row(
                seen_input(2),
                InputLifecycleState::Queued,
                peer_origin(seen_peer),
                2,
            )],
            running: Vec::new(),
            ended: vec![
                input_row(seen_input(0), InputLifecycleState::Consumed, None, 10),
                input_row(seen_input(1), InputLifecycleState::Consumed, None, 11),
            ],
        };
        let quiet_queue = queue_with(vec![sender_entry(seen_peer, seen_rows.clone())], Vec::new());

        // The heavy scene. The kept sender has a full list of its own and
        // there is a lifecycle notice about it. The three hundred others
        // handed off around the seen sender, and the queue's bound on the
        // senders that have an entry took the seen sender's: the queue keeps
        // nothing of it. In the ledger the kept sender has more waiting,
        // running and ended rows than any tail, every ended one newer than
        // the seen sender's.
        let more = SESSION_INPUTS_ENDED_TAIL_MAX + 8;
        let kept_rows: Vec<_> = (0..meerkat_core::PEER_INGRESS_RECENT_DELIVERED_PER_SENDER)
            .map(|at| delivered_row(kept_peer, 100 + at as u64))
            .collect();
        let mut notice = delivered_row(seen_peer, 50);
        notice.class = PeerInputClass::PeerLifecycleAdded;
        let other_entry = |index: usize| {
            sender_entry(
                other_peers[index],
                vec![delivered_row(other_peers[index], 200 + index as u64)],
            )
        };
        let mut heavy_senders: Vec<_> = (0..others / 2).map(other_entry).collect();
        heavy_senders.push(sender_entry(kept_peer, kept_rows.clone()));
        heavy_senders.extend((others / 2..others).map(other_entry));
        let heavy_queue = queue_with(heavy_senders, vec![notice]);
        let heavy_ledger = || {
            let mut ledger = seen_ledger();
            for at in 0..more as i64 {
                let kept_row = |phase, origin| {
                    input_row(InputId(uuid::Uuid::new_v4()), phase, origin, 1_000 + at)
                };
                ledger.waiting.push(kept_row(
                    InputLifecycleState::Queued,
                    peer_origin(kept_peer),
                ));
                ledger.running.push(kept_row(
                    InputLifecycleState::Applied,
                    peer_origin(kept_peer),
                ));
                ledger.ended.push(kept_row(
                    InputLifecycleState::Consumed,
                    peer_origin(kept_peer),
                ));
                // Ended rows whose origin is retired and that no delivered
                // row names.
                ledger
                    .ended
                    .push(kept_row(InputLifecycleState::Consumed, None));
            }
            for peer in &other_peers {
                ledger.waiting.push(input_row(
                    InputId(uuid::Uuid::new_v4()),
                    InputLifecycleState::Queued,
                    peer_origin(*peer),
                    3_000,
                ));
            }
            for row in &kept_rows {
                ledger.ended.push(input_row(
                    row.runtime_input_id.clone().unwrap(),
                    InputLifecycleState::Consumed,
                    None,
                    5_000,
                ));
            }
            ledger
        };

        // A caller who is not shown the kept sender nor the others.
        let caller = sight(true, false);
        let quiet = answer(&caller, &quiet_queue, seen_ledger(), 2);
        let heavy = answer(&caller, &heavy_queue, heavy_ledger(), 2);
        assert_eq!(heavy, quiet);
        assert_eq!(format!("{heavy:?}"), format!("{quiet:?}"));

        // And what that answer holds: nothing whose bound is shared between
        // senders, and the seen sender's queued input and counts, whole.
        assert_eq!(quiet.completeness, MemberInboxCompleteness::MayBeIncomplete);
        assert_eq!(quiet.delivered, Observed::Hidden);
        assert_eq!(quiet.ended_tail, Observed::Hidden);
        let waiting = quiet.waiting.value().expect("the ledger was read");
        assert_eq!(
            waiting
                .iter()
                .map(|row| (row.input_id.clone(), row.sender.clone()))
                .collect::<Vec<_>>(),
            vec![(seen_input(2), Some(MemberInboxSender::Member(seen.clone())))]
        );
        assert_eq!(quiet.running, Observed::Observed { value: Vec::new() });
        assert_eq!(
            quiet
                .senders
                .iter()
                .map(|counts| (
                    counts.sender.clone(),
                    counts.arriving.clone(),
                    counts.waiting.clone(),
                    counts.running.clone()
                ))
                .collect::<Vec<_>>(),
            vec![(
                MemberInboxSender::Member(seen.clone()),
                counted(0),
                counted(1),
                counted(0)
            )]
        );
        assert!(
            quiet
                .senders
                .iter()
                .all(|counts| counts.delivered_kept == Observed::Hidden),
            "nothing of what the queue keeps of a sender is said"
        );
        // Hidden is said of who asked, also where nothing could be read.
        let unread = join_inbox(
            &AgentIdentity::from("receiver"),
            &caller,
            Err(MemberInboxUnread::NoCommsRuntime),
            Err(MemberInboxUnread::NoRuntimeAdapter),
            2,
            SenderCounts::new(),
        );
        assert_eq!(unread.delivered, Observed::Hidden);
        assert_eq!(unread.ended_tail, Observed::Hidden);
        assert_eq!(
            unread.arriving,
            Observed::NotObserved {
                cause: MemberInboxUnread::NoCommsRuntime
            }
        );
        assert_eq!(
            unread.waiting,
            Observed::NotObserved {
                cause: MemberInboxUnread::NoRuntimeAdapter
            }
        );

        // A caller entitled to every member reads the history as the queue
        // and the ledger hold it: the kept sender's rows, the others' and the
        // notice, none of the seen sender (the queue's bound took its
        // entry), and the tail is the newest of all ended rows.
        let all = answer(&sight(false, true), &heavy_queue, heavy_ledger(), 2);
        assert_eq!(all.completeness, MemberInboxCompleteness::Complete);
        let delivered = all.delivered.value().expect("the queue was read");
        assert_eq!(delivered.len(), kept_rows.len() + others + 1);
        assert!(
            delivered
                .iter()
                .filter(|row| row.class != PeerInputClass::PeerLifecycleAdded)
                .all(|row| row.sender != MemberInboxSender::Member(seen.clone())),
            "the seen sender has no delivered row left"
        );
        assert_eq!(all.senders.len(), 2 + others);
        let kept_of = |sender: &MemberInboxSender| {
            all.senders
                .iter()
                .find(|counts| counts.sender == *sender)
                .map(|counts| counts.delivered_kept.clone())
        };
        assert_eq!(
            kept_of(&MemberInboxSender::Member(seen.clone())),
            Some(Observed::Observed { value: 0 }),
            "the queue keeps nothing of the seen sender"
        );
        assert_eq!(
            kept_of(&MemberInboxSender::Member(kept.clone())),
            Some(Observed::Observed {
                value: kept_rows.len()
            })
        );

        // And it is told why a part was not read.
        let unread_all = join_inbox(
            &AgentIdentity::from("receiver"),
            &sight(false, true),
            Err(MemberInboxUnread::NoCommsRuntime),
            Ok(seen_ledger()),
            2,
            SenderCounts::new(),
        );
        assert_eq!(
            unread_all
                .senders
                .iter()
                .map(|counts| counts.delivered_kept.clone())
                .collect::<Vec<_>>(),
            vec![Observed::NotObserved {
                cause: MemberInboxUnread::NoCommsRuntime
            }]
        );
        let ended = all.ended_tail.value().expect("the ledger was read");
        assert_eq!(ended.len(), 2);
        assert!(
            ended
                .iter()
                .all(|row| row.sender == Some(MemberInboxSender::Member(kept.clone()))),
            "the newest ended rows are the kept sender's"
        );
        assert_eq!(
            all.waiting.value().expect("the ledger was read").len(),
            1 + more + others
        );
    }

    /// The sight of a caller on a receiver with two senders: `seen`, and
    /// `kept`, which only a caller entitled to every member is shown.
    fn two_sender_sight(seen: PeerId, kept: PeerId, entitled_to_all: bool) -> SenderSight {
        let kept_member = AgentIdentity::from("kept");
        SenderSight {
            by_peer: BTreeMap::from([
                (seen, AgentIdentity::from("seen")),
                (kept, kept_member.clone()),
            ]),
            hidden: if entitled_to_all {
                BTreeSet::new()
            } else {
                BTreeSet::from([kept_member])
            },
            entitled_to_all,
        }
    }

    /// A sight the host states itself leaves out the rows and the counts of
    /// a sender it hides, as the audience's sight does. The hidden sender
    /// has inputs waiting and running when the viewer reads; the answer is
    /// the one the viewer gets when that sender sent nothing, byte for
    /// byte, and it is the answer of the audience's sight over the same
    /// members.
    #[test]
    fn a_host_stated_sight_leaves_out_what_a_hidden_sender_has_waiting_and_running() {
        struct KeptHidden;
        impl MemberInboxSight for KeptHidden {
            fn hides(&self, _member: &AgentIdentity, labels: &BTreeMap<String, String>) -> bool {
                labels.contains_key("kept_for")
            }
        }

        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let seen = AgentIdentity::from("seen");
        let kept = AgentIdentity::from("kept");
        let plain = BTreeMap::new();
        let kept_labels = BTreeMap::from([("kept_for".to_string(), "vault".to_string())]);
        let stated = sight_stated_over(
            [
                (&seen, &plain, Some(seen_peer)),
                (&kept, &kept_labels, Some(kept_peer)),
            ]
            .into_iter(),
            &KeptHidden,
        );

        // The seen sender in both scenes: one input that waits.
        let seen_input = InputId(uuid::Uuid::new_v4());
        let seen_waits = |sequence| {
            input_row_admitted(
                seen_input.clone(),
                InputLifecycleState::Queued,
                peer_origin(seen_peer),
                1,
                sequence,
            )
        };
        let quiet = || LedgerRows {
            running: Vec::new(),
            waiting: vec![seen_waits(1)],
            ended: Vec::new(),
        };
        // The hidden sender's inputs: one a run has taken, two that wait
        // before and after the seen sender's.
        let kept_row = |phase, sequence| {
            input_row_admitted(
                InputId(uuid::Uuid::new_v4()),
                phase,
                peer_origin(kept_peer),
                0,
                sequence,
            )
        };
        let busy = || LedgerRows {
            running: vec![kept_row(InputLifecycleState::Applied, 1)],
            waiting: vec![
                kept_row(InputLifecycleState::Queued, 2),
                seen_waits(3),
                kept_row(InputLifecycleState::Queued, 4),
            ],
            ended: Vec::new(),
        };
        let of_kept = |rows: &[SessionInputRow]| {
            rows.iter()
                .filter(|row| row.origin_peer_id() == Some(kept_peer.0.to_string().as_str()))
                .count()
        };
        assert_eq!(
            (of_kept(&busy().running), of_kept(&busy().waiting)),
            (1, 2),
            "the hidden sender has inputs running and waiting when the viewer reads"
        );
        let queue = queue_with(Vec::new(), Vec::new());

        let quiet_answer = answer(&stated, &queue, quiet(), 2);
        let busy_answer = answer(&stated, &queue, busy(), 2);
        assert_eq!(
            busy_answer, quiet_answer,
            "a sender the stated sight hides changes nothing the viewer is shown"
        );
        assert_eq!(format!("{busy_answer:?}"), format!("{quiet_answer:?}"));
        assert_eq!(
            busy_answer.completeness,
            MemberInboxCompleteness::MayBeIncomplete
        );
        let senders: Vec<_> = busy_answer
            .senders
            .iter()
            .map(|counts| {
                (
                    counts.sender.clone(),
                    counts.waiting.clone(),
                    counts.running.clone(),
                )
            })
            .collect();
        assert_eq!(
            senders,
            vec![(
                MemberInboxSender::Member(seen.clone()),
                counted(1),
                counted(0)
            )],
            "the seen sender's count alone"
        );
        assert_eq!(
            busy_answer,
            answer(
                &two_sender_sight(seen_peer, kept_peer, false),
                &queue,
                busy(),
                2
            ),
            "the stated sight reads as the audience's sight over the same members"
        );
    }

    /// A caller who is not entitled to every member gets the same answer,
    /// byte for byte, however many inputs of senders it is not shown the
    /// member admitted before, between and after the inputs of a sender it
    /// is shown, while those inputs wait and run in both scenes. The session
    /// numbers its admitted inputs with one counter over every sender, so
    /// that number is said only to a caller entitled to every member.
    #[test]
    fn what_a_member_admitted_from_hidden_senders_changes_nothing_a_caller_is_shown() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let ran = InputId(uuid::Uuid::new_v4());
        let first = InputId(uuid::Uuid::new_v4());
        let second = InputId(uuid::Uuid::new_v4());
        // The seen sender in both scenes: one input a run has taken, two
        // that wait, admitted as the session's `sequences`.
        let seen_rows = |sequences: [u64; 3]| LedgerRows {
            running: vec![input_row_admitted(
                ran.clone(),
                InputLifecycleState::Applied,
                peer_origin(seen_peer),
                0,
                sequences[0],
            )],
            waiting: vec![
                input_row_admitted(
                    first.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(seen_peer),
                    1,
                    sequences[1],
                ),
                input_row_admitted(
                    second.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(seen_peer),
                    2,
                    sequences[2],
                ),
            ],
            ended: Vec::new(),
        };
        // Nobody else sent: the seen sender's inputs are the session's first
        // three.
        let quiet = || seen_rows([1, 2, 3]);
        // The kept sender's inputs were admitted before, between and after
        // them, and wait and run beside them in the backlog's order.
        let busy = || {
            let mut ledger = seen_rows([5, 9, 14]);
            let kept_row = |phase, sequence| {
                input_row_admitted(
                    InputId(uuid::Uuid::new_v4()),
                    phase,
                    peer_origin(kept_peer),
                    0,
                    sequence,
                )
            };
            for sequence in 1..=4 {
                ledger
                    .running
                    .push(kept_row(InputLifecycleState::Applied, sequence));
            }
            for sequence in [6, 7, 8, 10, 11, 12, 13, 15] {
                ledger
                    .waiting
                    .push(kept_row(InputLifecycleState::Queued, sequence));
            }
            ledger.running.sort_by_key(|row| row.admission_sequence);
            ledger.waiting.sort_by_key(|row| row.admission_sequence);
            ledger
        };
        let queue = queue_with(Vec::new(), Vec::new());

        let caller = two_sender_sight(seen_peer, kept_peer, false);
        let quiet_answer = answer(&caller, &queue, quiet(), 2);
        let busy_answer = answer(&caller, &queue, busy(), 2);
        assert_eq!(busy_answer, quiet_answer);
        assert_eq!(format!("{busy_answer:?}"), format!("{quiet_answer:?}"));

        // What that answer holds of the seen sender's inputs: each row, in
        // the backlog's order, and no number that counts other senders'.
        let ids = |rows: &Observed<Vec<MemberInboxInput>, MemberInboxUnread>| {
            rows.value()
                .expect("the ledger was read")
                .iter()
                .map(|row| (row.input_id.clone(), row.admission_sequence))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&busy_answer.waiting),
            vec![(first.clone(), None), (second.clone(), None)]
        );
        assert_eq!(ids(&busy_answer.running), vec![(ran.clone(), None)]);

        // A caller entitled to every member reads the session's own numbers.
        let all = answer(
            &two_sender_sight(seen_peer, kept_peer, true),
            &queue,
            busy(),
            2,
        );
        let waiting = ids(&all.waiting);
        assert_eq!(waiting.len(), 10);
        assert!(waiting.contains(&(first, Some(9))));
        assert!(waiting.contains(&(second, Some(14))));
        assert!(ids(&all.running).contains(&(ran, Some(5))));
    }

    /// What the queue keeps of a sender's hand-offs is kept under a bound on
    /// how many senders have an entry, so whether a sender has one can move
    /// with other senders. A caller who is not entitled to every member is
    /// told nothing of it: its answer is the same, byte for byte, whether
    /// the queue keeps rows of the sender it is shown or keeps nothing of
    /// that sender, and names no sender that has nothing queued, waiting or
    /// running.
    #[test]
    fn what_the_queue_keeps_of_a_shown_sender_changes_nothing_a_caller_is_shown() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let seen_rows: Vec<_> = (0..3).map(|at| delivered_row(seen_peer, at)).collect();
        let with_entry = queue_with(vec![sender_entry(seen_peer, seen_rows)], Vec::new());
        let without_entry = queue_with(Vec::new(), Vec::new());

        let caller = two_sender_sight(seen_peer, kept_peer, false);
        let kept = answer(&caller, &with_entry, LedgerRows::default(), 2);
        let gone = answer(&caller, &without_entry, LedgerRows::default(), 2);
        assert_eq!(kept, gone);
        assert_eq!(format!("{kept:?}"), format!("{gone:?}"));
        assert!(
            kept.senders.is_empty(),
            "no sender has anything queued, waiting or running: {:?}",
            kept.senders
        );
        assert_eq!(kept.delivered, Observed::Hidden);

        // A caller entitled to every member reads the rows the queue keeps.
        let all = answer(
            &two_sender_sight(seen_peer, kept_peer, true),
            &with_entry,
            LedgerRows::default(),
            2,
        );
        assert_eq!(all.delivered.value().expect("the queue was read").len(), 3);
        assert_eq!(
            all.senders
                .iter()
                .map(|counts| counts.delivered_kept.clone())
                .collect::<Vec<_>>(),
            vec![Observed::Observed { value: 3 }],
            "and how many it keeps of the sender"
        );
    }

    /// An input no peer sent (an operator's, a flow step, an external event)
    /// comes from somebody the audience was not asked about. A caller who is
    /// not entitled to every member is not shown it, queued, waiting or
    /// running, and gets the same answer, byte for byte, with and without
    /// such inputs. A caller entitled to every member reads them as rows
    /// without a sending peer.
    #[test]
    fn an_input_no_peer_sent_is_shown_only_to_a_caller_entitled_to_every_member() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let seen_input = InputId(uuid::Uuid::new_v4());
        let quiet = || LedgerRows {
            waiting: vec![input_row_admitted(
                seen_input.clone(),
                InputLifecycleState::Queued,
                peer_origin(seen_peer),
                1,
                1,
            )],
            running: Vec::new(),
            ended: Vec::new(),
        };
        let with_no_peer_inputs = || {
            let mut ledger = quiet();
            let row = |phase, origin, sequence| {
                input_row_admitted(
                    InputId(uuid::Uuid::new_v4()),
                    phase,
                    Some(origin),
                    3,
                    sequence,
                )
            };
            ledger
                .waiting
                .push(row(InputLifecycleState::Queued, InputOrigin::Operator, 2));
            ledger.waiting.push(row(
                InputLifecycleState::Queued,
                InputOrigin::External {
                    source_name: "webhook".to_string(),
                },
                3,
            ));
            ledger.running.push(row(
                InputLifecycleState::Applied,
                InputOrigin::Flow {
                    flow_id: "review".to_string(),
                    step_index: 0,
                },
                4,
            ));
            ledger
        };
        let queue = queue_with(Vec::new(), Vec::new());

        let caller = two_sender_sight(seen_peer, kept_peer, false);
        let quiet_answer = answer(&caller, &queue, quiet(), 2);
        let other_answer = answer(&caller, &queue, with_no_peer_inputs(), 2);
        assert_eq!(other_answer, quiet_answer);
        assert_eq!(format!("{other_answer:?}"), format!("{quiet_answer:?}"));
        assert_eq!(
            other_answer
                .waiting
                .value()
                .expect("the ledger was read")
                .len(),
            1,
            "the seen sender's input, and no other"
        );
        // The same holds for an item the queue holds from no peer.
        assert_eq!(
            caller.queue_sender(PeerInputClass::PlainEvent, None, None),
            None
        );

        let all_caller = two_sender_sight(seen_peer, kept_peer, true);
        let all = answer(&all_caller, &queue, with_no_peer_inputs(), 2);
        let no_peer = |rows: &Observed<Vec<MemberInboxInput>, MemberInboxUnread>| {
            rows.value()
                .expect("the ledger was read")
                .iter()
                .filter(|row| row.sender == Some(MemberInboxSender::NoPeer))
                .count()
        };
        assert_eq!(no_peer(&all.waiting), 2);
        assert_eq!(no_peer(&all.running), 1);
        assert_eq!(
            all_caller.queue_sender(PeerInputClass::PlainEvent, None, None),
            Some(MemberInboxSender::NoPeer)
        );
    }

    /// A ledger row of `peer` that ended superseded by the input `by`.
    fn superseded_row(
        input_id: InputId,
        peer: PeerId,
        by: &InputId,
        updated_secs: i64,
        sequence: u64,
    ) -> SessionInputRow {
        let mut row = input_row_admitted(
            input_id,
            InputLifecycleState::Superseded,
            peer_origin(peer),
            updated_secs,
            sequence,
        );
        row.terminal_outcome = Some(InputTerminalOutcome::Superseded {
            superseded_by: by.clone(),
        });
        row
    }

    /// The runtime's read over `rows`, with a tail of `ended_tail` ended rows.
    fn ledger_read(rows: Vec<SessionInputRow>, ended_tail: usize) -> SessionInputsRead {
        SessionInputsRead::from_rows(
            meerkat_runtime::terminal_status::TerminalWitnessSource::LiveRuntime,
            rows,
            ended_tail,
        )
    }

    /// What a caller is told an input replaced.
    fn replaced(
        inputs: Vec<InputId>,
        complete: bool,
    ) -> Observed<MemberInputReplaced, MemberInboxUnread> {
        Observed::Observed {
            value: MemberInputReplaced { inputs, complete },
        }
    }

    /// A caller entitled to every member is told what an input replaced and
    /// what took its place, by ids: a sender's latest word names the earlier
    /// ones it ended, oldest end first, an ended one names the input that
    /// took its place, and an input beside them names neither. The answer
    /// says whether it is the whole one from the ledger's own count of
    /// ended rows beyond the read. An id the ledger holds no row of has no
    /// cause.
    #[test]
    fn a_caller_entitled_to_every_member_is_told_what_an_input_replaced() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let [first, second, latest, beside] = [(); 4].map(|()| InputId(uuid::Uuid::new_v4()));
        let rows = || {
            vec![
                superseded_row(first.clone(), seen_peer, &second, 1, 1),
                superseded_row(second.clone(), seen_peer, &latest, 2, 2),
                input_row_admitted(
                    latest.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(seen_peer),
                    3,
                    3,
                ),
                input_row_admitted(
                    beside.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(kept_peer),
                    4,
                    4,
                ),
            ]
        };
        let all_caller = two_sender_sight(seen_peer, kept_peer, true);
        let cause = |id: &InputId, ended_tail: usize| {
            shown_cause(&all_caller, ledger_read(rows(), ended_tail), id)
        };

        assert_eq!(
            cause(&latest, 8),
            Some((replaced(vec![second.clone()], true), None))
        );
        assert_eq!(
            cause(&second, 8),
            Some((replaced(vec![first.clone()], true), Some(latest.clone())))
        );
        assert_eq!(
            cause(&first, 8),
            Some((replaced(Vec::new(), true), Some(second.clone())))
        );
        assert_eq!(cause(&beside, 8), Some((replaced(Vec::new(), true), None)));
        assert_eq!(cause(&InputId(uuid::Uuid::new_v4()), 8), None);

        // A tail of one ended row: the older ended row lies beyond it, and
        // the answer says that it may not be the whole one.
        assert_eq!(
            cause(&latest, 1),
            Some((replaced(vec![second.clone()], false), None))
        );
    }

    /// An input of a sender the caller is not shown has no cause for that
    /// caller, as an id the ledger holds no row of has none: waiting,
    /// running or ended, and whether or not the caller is entitled to every
    /// member. And what an input replaced is named only among the rows the
    /// caller is shown: a row of a hidden sender is never named.
    #[test]
    fn an_input_of_a_hidden_sender_has_no_cause_and_is_never_named() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let [seen_latest, kept_first, kept_latest, kept_running] =
            [(); 4].map(|()| InputId(uuid::Uuid::new_v4()));
        let rows = || {
            vec![
                // The kept sender's earlier word ended superseded by an
                // input of the seen sender: a pair no sender's brief makes,
                // which the read must still not name.
                superseded_row(kept_first.clone(), kept_peer, &seen_latest, 1, 1),
                input_row_admitted(
                    seen_latest.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(seen_peer),
                    2,
                    2,
                ),
                input_row_admitted(
                    kept_latest.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(kept_peer),
                    3,
                    3,
                ),
                input_row_admitted(
                    kept_running.clone(),
                    InputLifecycleState::Applied,
                    peer_origin(kept_peer),
                    4,
                    4,
                ),
            ]
        };
        // A sight that hides the kept sender and still says it is entitled
        // to every member (a host's sight that broke its contract), and the
        // sight of a caller who is not entitled.
        let mut hides_kept = two_sender_sight(seen_peer, kept_peer, true);
        hides_kept.hidden = BTreeSet::from([AgentIdentity::from("kept")]);
        let restricted = two_sender_sight(seen_peer, kept_peer, false);

        for sight in [&hides_kept, &restricted] {
            for hidden in [&kept_first, &kept_latest, &kept_running] {
                assert_eq!(
                    shown_cause(sight, ledger_read(rows(), 8), hidden),
                    None,
                    "an input of a hidden sender reads as an id the ledger does not hold"
                );
            }
        }
        // The seen sender's input is shown, and the hidden sender's row that
        // ended superseded by it is not named.
        assert_eq!(
            shown_cause(&hides_kept, ledger_read(rows(), 8), &seen_latest),
            Some((replaced(Vec::new(), true), None))
        );
    }

    /// A caller who is not entitled to every member can ask only about an
    /// input that waits or runs of a sender it is shown. What such an input
    /// replaced reads hidden on every answer, and an ended input has no
    /// cause for that caller: the ledger's ended tail is one tail over all
    /// senders. So the caller is answered the same, byte for byte, whatever
    /// ended, however many inputs ended, whatever the senders it is not
    /// shown sent and whatever no peer sent.
    #[test]
    fn a_restricted_caller_is_told_nothing_that_moves_with_ended_or_hidden_inputs() {
        let seen_peer = PeerId(uuid::Uuid::new_v4());
        let kept_peer = PeerId(uuid::Uuid::new_v4());
        let [seen_first, seen_latest, seen_running] =
            [(); 3].map(|()| InputId(uuid::Uuid::new_v4()));
        let quiet = || {
            vec![
                input_row_admitted(
                    seen_latest.clone(),
                    InputLifecycleState::Queued,
                    peer_origin(seen_peer),
                    2,
                    2,
                ),
                input_row_admitted(
                    seen_running.clone(),
                    InputLifecycleState::Applied,
                    peer_origin(seen_peer),
                    3,
                    3,
                ),
            ]
        };
        let busy = || {
            let mut rows = quiet();
            // The seen sender's earlier word, ended superseded by its latest.
            rows.push(superseded_row(
                seen_first.clone(),
                seen_peer,
                &seen_latest,
                1,
                1,
            ));
            // Ended inputs of the kept sender beyond every tail, one of them
            // superseded by the seen sender's latest, and inputs of the kept
            // sender and of no peer that wait.
            let beyond_every_tail =
                u64::try_from(SESSION_INPUTS_ENDED_TAIL_MAX).expect("a small bound") + 5;
            for n in 0..beyond_every_tail {
                rows.push(superseded_row(
                    InputId(uuid::Uuid::new_v4()),
                    kept_peer,
                    &seen_latest,
                    10 + i64::try_from(n).expect("a small count"),
                    10 + n,
                ));
            }
            rows.push(input_row_admitted(
                InputId(uuid::Uuid::new_v4()),
                InputLifecycleState::Queued,
                peer_origin(kept_peer),
                500,
                500,
            ));
            rows.push(input_row_admitted(
                InputId(uuid::Uuid::new_v4()),
                InputLifecycleState::Queued,
                Some(InputOrigin::Operator),
                501,
                501,
            ));
            rows
        };
        let restricted = two_sender_sight(seen_peer, kept_peer, false);

        for asked in [&seen_latest, &seen_running] {
            let quiet_answer = shown_cause(&restricted, ledger_read(quiet(), 8), asked);
            assert_eq!(
                quiet_answer,
                Some((Observed::Hidden, None)),
                "what a shown input replaced reads hidden to a caller who is not entitled"
            );
            // Whatever tail the ledger was read with, and whatever else it
            // holds, the answer is the same one.
            for ended_tail in [0, 8, SESSION_INPUTS_ENDED_TAIL_MAX] {
                let busy_answer = shown_cause(&restricted, ledger_read(busy(), ended_tail), asked);
                assert_eq!(busy_answer, quiet_answer);
                assert_eq!(format!("{busy_answer:?}"), format!("{quiet_answer:?}"));
            }
        }
        // An ended input, the seen sender's own, has no cause for this
        // caller, as an id the ledger does not hold has none.
        assert_eq!(
            shown_cause(&restricted, ledger_read(busy(), 8), &seen_first),
            None
        );
        assert_eq!(
            shown_cause(
                &restricted,
                ledger_read(busy(), 8),
                &InputId(uuid::Uuid::new_v4())
            ),
            None
        );
    }
}
