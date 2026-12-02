//! A sender's later read of what became of its own peer send.
//!
//! A send to a peer returns the id of its envelope (a request's interaction
//! id is that same id). With that id the sender can ask, later, what became
//! of the input the peer admitted for it. Three parties hold the facts:
//!
//! - the sender's own session keeps, for its last sends, whom each went to
//!   and when ([`PeerSendRecord`]);
//! - the receiving runtime keeps a row for every input it admitted, with its
//!   lifecycle state and clocks, and answers from that row
//!   ([`ReceivedPeerInputStatus`], through [`ReceivedPeerInputStatusSource`]);
//! - the transport carries one question and one answer between the two. The
//!   question is a read: it delivers nothing to the receiving agent, queues
//!   nothing for it and changes none of its rows.
//!
//! The receiving runtime admits a peer delivery under a key made of the
//! verified sender's peer id and the envelope id, and it looks the row up
//! under the asking peer's verified id. A peer therefore reaches only inputs
//! it sent itself; for any other id the answer is the same as for an id
//! nobody ever sent.

use crate::comms::PeerId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What became of a peer input the receiving runtime admitted, as that
/// runtime's own input row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerSendState {
    /// Admitted and waiting: no run has taken it.
    Queued,
    /// A run took it and has not finished with it.
    Running,
    /// A run took it and finished with it: the receiving runtime counts the
    /// input as consumed. It does not say the run did what was asked.
    Finished,
    /// A run took it and failed; the input ended with that run's error.
    RunFailed,
    /// It ended before anything took it up (the receiver was retired, reset,
    /// stopped or destroyed, or the input was cancelled or expired).
    EndedWithoutRun,
    /// It had been taken up (a run held it, or an attempt at it was counted
    /// and it was queued again) and ended before a run finished with it.
    EndedUnfinished,
    /// A later input of the same sender replaced it before a run took it.
    Superseded,
    /// It was folded into another input before a run took it.
    Coalesced,
    /// A run consumed it at a boundary the receiving runtime recovered
    /// after a restart, without the input's own receipt: what the run did
    /// for it is not known.
    OutcomeUnknown,
}

impl PeerSendState {
    /// The stable word for this state on the wire and in tool answers.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::RunFailed => "run_failed",
            Self::EndedWithoutRun => "ended_without_run",
            Self::EndedUnfinished => "ended_unfinished",
            Self::Superseded => "superseded",
            Self::Coalesced => "coalesced",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }

    /// Whether the input can still change state at the receiver.
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

/// The receiving runtime's answer for one input it admitted from the asking
/// peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReceivedPeerInputStatus {
    /// The input's state at the time of the answer.
    pub state: PeerSendState,
    /// While the input is [`PeerSendState::Queued`]: how long it has been
    /// waiting since the runtime admitted it, as the difference of two
    /// readings of the receiving host's own clock. No clock of the sender
    /// enters it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_for_ms: Option<u64>,
}

impl ReceivedPeerInputStatus {
    /// An answer for one admitted input: its state, and while it is queued
    /// how long it has waited.
    pub const fn new(state: PeerSendState, queued_for_ms: Option<u64>) -> Self {
        Self {
            state,
            queued_for_ms,
        }
    }
}

/// The receiving side of the read: answers from the runtime's input rows.
///
/// A runtime installs one into its session's comms runtime
/// ([`crate::agent::CommsRuntime::install_received_peer_input_status_source`]).
/// `sender` is always the verified signer of the question, never a field of
/// it. `None` means the runtime holds no input admitted from `sender` under
/// `envelope_id`: it never did, or the row is gone. The two are not told
/// apart, and neither is an input another peer sent under that id.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait ReceivedPeerInputStatusSource: Send + Sync {
    async fn received_peer_input_status(
        &self,
        sender: PeerId,
        envelope_id: Uuid,
    ) -> Option<ReceivedPeerInputStatus>;
}

/// What a session's machine keeps for one of its own last sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerSendRecord {
    /// The peer the send was routed to.
    pub addressee: PeerId,
    /// When the send returned (with its receipt, or with an ambiguous
    /// delivery), by the sending host's clock, in
    /// milliseconds since the Unix epoch.
    pub sent_at_ms: u64,
    /// The last state the addressee reported for the input, if it reported
    /// one: in its answer to an earlier read, or in the one answer it gives
    /// when an input it accepted ended there before a run finished with it.
    pub last_state: Option<PeerSendState>,
}

impl PeerSendRecord {
    /// The record of one send: who it was routed to, when it returned, and
    /// the last state its addressee reported, if any.
    pub const fn new(
        addressee: PeerId,
        sent_at_ms: u64,
        last_state: Option<PeerSendState>,
    ) -> Self {
        Self {
            addressee,
            sent_at_ms,
            last_state,
        }
    }
}

/// Why the addressee did not answer a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PeerSendUnanswered {
    /// The addressee is no longer a trusted peer of this session, or nobody
    /// was reached at its route: it is offline, over a socket its host did
    /// not take the connection within the time a send has, or, in process,
    /// it does not trust this session now. The peer's runtime was not asked.
    PeerNotReachable,
    /// The addressee was reached and gave no answer to the question: its
    /// runtime does not serve this read (an older release, or a host that
    /// installed no source), it did not answer within the time a send waits
    /// for it, or, over a socket, it does not answer this session (it does
    /// not trust it now) and closed the connection without a frame, as it
    /// does for any ingress it refuses. These are not told apart, so the
    /// reason says nothing about what the addressee holds.
    PeerCannotAnswer,
}

impl PeerSendUnanswered {
    /// The stable word for this reason in tool answers.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PeerNotReachable => "peer_not_reachable",
            Self::PeerCannotAnswer => "peer_cannot_answer",
        }
    }
}

/// Where the state of a read comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeerSendAnswer {
    /// The addressee answered now. `None` state: it holds no input of this
    /// session under that id (it never received it, or keeps it no more).
    Peer(Option<ReceivedPeerInputStatus>),
    /// The addressee did not answer; the state is the last one this
    /// session recorded for the send, if any.
    LastRecorded {
        state: Option<PeerSendState>,
        unanswered: PeerSendUnanswered,
    },
}

/// One read of a send this session made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerSendReading {
    /// The id the send returned.
    pub envelope_id: Uuid,
    /// The peer the send was routed to.
    pub addressee: PeerId,
    /// When the send returned (with its receipt, or with an ambiguous
    /// delivery), by the sending host's clock, in
    /// milliseconds since the Unix epoch.
    pub sent_at_ms: u64,
    /// The state this session had on record for the send before this read,
    /// if any. It matters when the addressee answers that it holds no such
    /// input: what it reported earlier is then all that is known.
    pub last_recorded: Option<PeerSendState>,
    pub answer: PeerSendAnswer,
}

impl PeerSendReading {
    /// One read of the send `envelope_id`: its record (`addressee`,
    /// `sent_at_ms`, `last_recorded`) and where the state of this read comes
    /// from.
    pub const fn new(
        envelope_id: Uuid,
        addressee: PeerId,
        sent_at_ms: u64,
        last_recorded: Option<PeerSendState>,
        answer: PeerSendAnswer,
    ) -> Self {
        Self {
            envelope_id,
            addressee,
            sent_at_ms,
            last_recorded,
            answer,
        }
    }

    /// When the send returned, as an RFC 3339 timestamp in UTC with
    /// millisecond precision. `None` for a clock reading no calendar date
    /// expresses.
    pub fn sent_at_rfc3339(&self) -> Option<String> {
        i64::try_from(self.sent_at_ms)
            .ok()
            .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
            .map(|sent_at| sent_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    }
}

/// The result of asking for a send by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeerSendRead {
    /// This session has no record of a send under that id: it made none, or
    /// the send is older than the record keeps, or it was made before the
    /// session's runtime last started. Nothing was asked of anyone.
    NotRecorded,
    Recorded(PeerSendReading),
}
