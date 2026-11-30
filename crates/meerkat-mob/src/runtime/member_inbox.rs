//! One member's inbox, read for a caller.
//!
//! What a member was sent has two owners, and this read joins them for one
//! member without recording or deciding anything:
//!
//! - the member's comms queue holds an item from its arrival until the
//!   runtime takes it (`arriving`), and keeps the items it handed off, each
//!   sender's most recent ones in that sender's own bounded list, with the
//!   sender, both clocks and the outcome (`delivered`);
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
//!   ([`MemberToolAudience::shows_every_member_to`]) is shown nothing whose
//!   bound is shared between senders. The queue's delivered rows are kept
//!   under a bound on how many senders keep rows, and the ledger's ended
//!   tail is one tail over all senders: what a sender the caller is not
//!   shown does can move a shown sender's row in both. So for such a caller
//!   the delivered rows and the ended inputs read hidden, on every answer
//!   and whatever the member was sent. It is shown what is queued and
//!   running now, row by row for the senders it is shown, and each shown
//!   sender's own counts, which no other sender's traffic moves. However
//!   much, and however many, senders the caller is not shown send, the
//!   caller's answer is the same;
//! - whether the answer may be incomplete is said from the caller's
//!   entitlement alone, never from whether something was left out: a caller
//!   who is not entitled to every member is told so on every read, with no
//!   count and no name.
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
use meerkat_runtime::session_inputs::{SESSION_INPUTS_ENDED_TAIL_MAX, SessionInputRow};
use meerkat_runtime::{InputLifecycleState, InputTerminalOutcome};

use super::MobHandle;
use crate::error::MobError;
use crate::ids::AgentIdentity;

/// Who sent a row of a member's inbox.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemberInboxSender {
    /// A member of the same mob: the roster holds it with the sender's comms
    /// peer id.
    Member(AgentIdentity),
    /// A comms peer that is no member of this mob.
    Peer {
        peer_id: PeerId,
        /// The display name fixed at ingress. Not an identity.
        display_name: Option<String>,
    },
    /// The row names no sending peer: a plain external event, an operator's
    /// input, a flow step or the system's own.
    NoPeer,
}

/// Why a part of a member's inbox was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
pub struct MemberInboxInput {
    pub input_id: InputId,
    /// Who sent it. For an input whose origin the ledger no longer holds,
    /// the sender is taken from the queue's delivered row of the same input
    /// where one is still kept; otherwise it is not known, and the row is
    /// shown without one only to a caller entitled to every member.
    pub sender: Option<MemberInboxSender>,
    pub phase: InputLifecycleState,
    pub admission_sequence: Option<u64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub terminal_outcome: Option<InputTerminalOutcome>,
}

/// What one sender sent the member, counted over the rows this answer shows
/// and the queue's hand-off counts for that sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberInboxSenderCounts {
    pub sender: MemberInboxSender,
    /// Items of this sender the comms queue holds now.
    pub arriving: usize,
    /// Items of this sender the queue handed off over its life, where the
    /// queue was read and counts the sender.
    pub delivered: Option<u64>,
    /// Admitted inputs of this sender that wait for a run.
    pub waiting: usize,
    /// Admitted inputs of this sender a run has taken.
    pub running: usize,
}

/// Whether the answer may leave something out because of who asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
pub struct MemberInboxRead {
    pub member: AgentIdentity,
    /// Said from the caller's entitlement alone.
    pub completeness: MemberInboxCompleteness,
    /// The comms queue's items that the runtime has not taken yet.
    pub arriving: Observed<Vec<MemberInboxArriving>, MemberInboxUnread>,
    /// The comms queue's hand-offs, oldest first: each sender's most recent
    /// ones. Hidden from a caller who is not entitled to every member, on
    /// every answer: the queue bounds how many senders keep rows, so a row
    /// here can move with what another sender does.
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
    /// caller is not shown has no entry, and no entry counts its items.
    pub senders: Vec<MemberInboxSenderCounts>,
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
            None => Some(MemberInboxSender::NoPeer),
        }
    }

    /// The sender of a ledger row, when the caller is shown the row:
    /// `Some(None)` is a row shown without a sender.
    fn input_sender(
        &self,
        row: &SessionInputRow,
        sender_by_input: &BTreeMap<uuid::Uuid, MemberInboxSender>,
    ) -> Option<Option<MemberInboxSender>> {
        match row.origin.as_ref() {
            Some(InputOrigin::Peer {
                peer_id,
                display_identity,
                ..
            }) => match peer_id.parse::<uuid::Uuid>() {
                // A peer the caller is not shown: the row is left out.
                Ok(peer_id) => Some(Some(self.peer(PeerId(peer_id), display_identity.clone())?)),
                // A peer id the ledger holds in a form this read cannot
                // name: shown to a caller entitled to all.
                Err(_) if self.entitled_to_all => Some(None),
                Err(_) => None,
            },
            Some(
                InputOrigin::Operator | InputOrigin::Flow { .. } | InputOrigin::External { .. },
            ) => Some(Some(MemberInboxSender::NoPeer)),
            // The system's own input, and an origin this read does not know:
            // what caused it is not read here, so it is shown only to a
            // caller entitled to every member.
            Some(_) if self.entitled_to_all => Some(Some(MemberInboxSender::NoPeer)),
            Some(_) => None,
            // The ledger no longer holds the origin: the queue's delivered
            // row of the same input says who sent it, where the caller is
            // shown that row.
            None => match sender_by_input.get(&row.input_id.0) {
                Some(sender) => Some(Some(sender.clone())),
                None if self.entitled_to_all => Some(None),
                None => None,
            },
        }
    }
}

type SenderCounts = BTreeMap<MemberInboxSender, MemberInboxSenderCounts>;

/// The counts of `sender`, created at zero on first use.
fn count_for<'a>(
    counts: &'a mut SenderCounts,
    sender: &MemberInboxSender,
) -> &'a mut MemberInboxSenderCounts {
    counts
        .entry(sender.clone())
        .or_insert_with(|| MemberInboxSenderCounts {
            sender: sender.clone(),
            arriving: 0,
            delivered: None,
            waiting: 0,
            running: 0,
        })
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
/// Every caller is shown the queued items of the senders it sees and those
/// senders' own counts. The delivered rows are read only for a caller
/// entitled to every member: the queue bounds how many senders keep rows,
/// so whether a sender still has its rows can depend on other senders.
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
    for sender_counts in &queue.delivered_by_sender {
        let Some(sender) = sight.peer(
            sender_counts.canonical_peer_id,
            sender_counts
                .display_name
                .as_ref()
                .map(|name| name.as_str().to_string()),
        ) else {
            continue;
        };
        // A sender's counts are its own: no other sender's traffic moves
        // them, so every caller is shown the counts of the senders it sees.
        count_for(counts, &sender).delivered = Some(sender_counts.total());
        // The rows are kept under a bound on how many senders keep rows:
        // only a caller entitled to every member reads them.
        if sight.entitled_to_all {
            sender_counts.recent.iter().for_each(&mut show);
        }
    }
    if sight.entitled_to_all {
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
                let sender = sight.input_sender(&row, sender_by_input)?;
                Some(MemberInboxInput {
                    input_id: row.input_id,
                    sender,
                    phase: row.phase,
                    admission_sequence: row.admission_sequence,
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
        senders: counts.into_values().collect(),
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
    use meerkat_runtime::SessionServiceRuntimeExt as _;

    let read = adapter
        .list_session_inputs(session_id, if entitled_to_all { ended_tail } else { 0 })
        .await
        .map_err(|_| MemberInboxUnread::RuntimeReadFailed)?;
    Ok(LedgerRows {
        waiting: read.waiting,
        running: read.running,
        ended: read.ended_tail,
    })
}

impl MobHandle {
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
        let sight = SenderSight {
            by_peer,
            hidden: self.members_hidden_from(caller, &members).await,
            entitled_to_all,
        };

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
        let shown = queue.map(|queue| shown_queue(&sight, &queue, &mut counts));

        #[cfg(feature = "runtime-adapter")]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = self.runtime_adapter.clone();
        #[cfg(not(feature = "runtime-adapter"))]
        let adapter: Option<Arc<meerkat_runtime::MeerkatMachine>> = None;
        let ledger = match (session_id.as_ref(), adapter.as_ref()) {
            (None, _) => Err(MemberInboxUnread::MemberNotBuilt),
            (Some(_), None) => Err(MemberInboxUnread::NoRuntimeAdapter),
            (Some(session_id), Some(adapter)) => {
                read_ledger(adapter, session_id, entitled_to_all, ended_tail).await
            }
        };

        Ok(join_inbox(
            member, &sight, shown, ledger, ended_tail, counts,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::PeerIngressSenderDeliveryCounts;
    use meerkat_core::interaction::PeerIngressTerminalOutcomeKind;
    use std::time::Duration;

    fn delivered_row(sender: PeerId, at_secs: u64) -> PeerIngressDeliveredSnapshot {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + at_secs);
        PeerIngressDeliveredSnapshot {
            raw_item_id: InteractionId(uuid::Uuid::new_v4()),
            interaction_id: Some(InteractionId(uuid::Uuid::new_v4())),
            class: PeerInputClass::ActionableMessage,
            kind: PeerIngressKind::Message,
            canonical_peer_id: Some(sender),
            display_name: None,
            runtime_input_id: Some(InputId(uuid::Uuid::new_v4())),
            enqueued_at: at,
            delivered_at: at,
            outcome: PeerIngressDeliveredOutcome::Runtime(PeerIngressTerminalOutcomeKind::Accepted),
        }
    }

    fn sender_entry(
        sender: PeerId,
        recent: Vec<PeerIngressDeliveredSnapshot>,
        accepted: u64,
    ) -> PeerIngressSenderDeliveryCounts {
        PeerIngressSenderDeliveryCounts {
            canonical_peer_id: sender,
            display_name: None,
            accepted,
            deduplicated: 0,
            rejected: 0,
            volatile_handed_off: 0,
            recent,
        }
    }

    fn input_row(
        input_id: InputId,
        phase: InputLifecycleState,
        origin: Option<InputOrigin>,
        updated_secs: i64,
    ) -> SessionInputRow {
        let base = chrono::DateTime::<chrono::Utc>::from_timestamp(1_800_000_000, 0)
            .expect("a fixed instant");
        SessionInputRow {
            input_id,
            phase,
            admission_sequence: None,
            origin,
            created_at: base,
            updated_at: base + chrono::Duration::seconds(updated_secs),
            terminal_outcome: (phase == InputLifecycleState::Consumed)
                .then_some(InputTerminalOutcome::Consumed),
            last_run_id: None,
            attempt_count: 0,
        }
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
        by_sender: Vec<PeerIngressSenderDeliveryCounts>,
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

    /// A caller who is not entitled to every member gets the same answer,
    /// byte for byte, whatever the senders it is not shown did: one of them
    /// sending more than every bound, three hundred of them handing off
    /// before and after the sender it is shown (which costs that sender its
    /// rows in the queue, whose bound is on how many senders keep rows), and
    /// more waiting, running and ended inputs of theirs than any tail. Its
    /// delivered rows and ended inputs read hidden in both scenes; what is
    /// queued and running of the shown sender, and that sender's own counts,
    /// are whole in both.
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
        let quiet_queue = queue_with(
            vec![sender_entry(seen_peer, seen_rows.clone(), 3)],
            Vec::new(),
        );

        // The heavy scene. The kept sender has a full list of its own and
        // there is a lifecycle notice about it. The three hundred others
        // handed off around the seen sender, and the queue's bound on the
        // senders that keep rows took the seen sender's rows: its entry keeps
        // its counts and reads no row. In the ledger the kept sender has more
        // waiting, running and ended rows than any tail, every ended one newer
        // than the seen sender's.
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
                1,
            )
        };
        let mut heavy_senders: Vec<_> = (0..others / 2).map(other_entry).collect();
        heavy_senders.push(sender_entry(seen_peer, Vec::new(), 3));
        heavy_senders.push(sender_entry(kept_peer, kept_rows.clone(), more as u64));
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
            quiet.senders,
            vec![MemberInboxSenderCounts {
                sender: MemberInboxSender::Member(seen.clone()),
                arriving: 0,
                delivered: Some(3),
                waiting: 1,
                running: 0,
            }]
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
        // notice, none of the seen sender (the queue's bound took them) but
        // its count, and the tail is the newest of all ended rows.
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
        let count_of = |sender: &MemberInboxSender| {
            all.senders
                .iter()
                .find(|counts| counts.sender == *sender)
                .and_then(|counts| counts.delivered)
        };
        assert_eq!(count_of(&MemberInboxSender::Member(seen)), Some(3));
        assert_eq!(
            count_of(&MemberInboxSender::Member(kept.clone())),
            Some(more as u64)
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
}
