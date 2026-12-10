//! Peer-interaction correlation identifiers and typed lifecycle state.
//!
//! A [`PeerCorrelationId`] is the canonical UUID that ties a peer request
//! (outbound envelope id, reservation key) to every subsequent progress /
//! terminal response (`in_reply_to`). It is the key of the MeerkatMachine DSL
//! substate maps `pending_peer_requests` and `inbound_peer_requests`.
//!
//! The typed state enums live here so the shell (comms runtime, drain task,
//! consumers of the registries) can read and branch on DSL-owned truth without
//! pulling the catalog DSL types through core's public surface.
//!
//! Added by W1-A (issue #264): collapses the peer request/response lifecycle
//! into a first-class MeerkatMachine substate. The registries that used to be
//! parallel bookkeeping (`subscriber_registry`, `interaction_stream_registry`)
//! become projections of these states, with cleanup driven by a typed DSL
//! effect on terminal transitions.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Canonical correlation identifier for the peer request/response lifecycle.
///
/// On the sender side, `PeerCorrelationId` is both the outbound request
/// envelope id and the reservation key for any stream subscription. On the
/// receiver side, every response envelope carries it as `in_reply_to`. The
/// sender routes a reply back to its originating request by matching on this
/// id — no local id-translation map.
///
/// Wrapping it in a newtype prevents raw-`Uuid` confusion at every site that
/// fires a DSL input, inserts into the subscriber registry, or closes out an
/// inbound request.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PeerCorrelationId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

impl PeerCorrelationId {
    /// Create a fresh correlation id (UUID v4).
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Construct from an existing UUID (e.g., an inbound request's envelope id).
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Return the underlying UUID.
    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl Default for PeerCorrelationId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for PeerCorrelationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl From<Uuid> for PeerCorrelationId {
    fn from(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

impl From<PeerCorrelationId> for Uuid {
    fn from(id: PeerCorrelationId) -> Self {
        id.0
    }
}

/// Typed lifecycle state of an outbound peer request (local is sender).
///
/// This enum spans both active and terminal states. The active lifetime
/// runs `Sent → AcceptedProgress` while the correlation id lives in
/// `pending_peer_requests`; terminal transitions remove the entry from the
/// map and emit `PeerInteractionStateChanged { new_state: <terminal> }`
/// followed by `PeerInteractionCleanup`. Callers observing via
/// [`crate::handles::PeerInteractionHandle::outbound_state`] therefore see
/// `Some(Sent | AcceptedProgress)` or `None` — terminal variants surface
/// only on the state-change effect, not on the active map.
///
/// Unit-variant on purpose — error detail travels on the typed DSL input
/// that drove the transition, not on the state enum.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[non_exhaustive]
pub enum OutboundPeerRequestState {
    /// Request sent; no response yet.
    #[default]
    Sent,
    /// At least one progress response (`ResponseStatus::Accepted`) has
    /// arrived; waiting on a terminal response.
    AcceptedProgress,
    /// Terminal: response with `Completed` status arrived. Reported on
    /// the state-change effect only; never stored in the active map.
    Completed,
    /// Terminal: response with `Failed` status arrived. Reported on the
    /// state-change effect only; never stored in the active map.
    Failed,
    /// Terminal: timed out before any terminal response arrived. Reported
    /// on the state-change effect only; never stored in the active map.
    TimedOut,
}

impl OutboundPeerRequestState {
    /// Is this a terminal state — i.e., the request lifecycle is done and the
    /// shell should drop any associated subscriber/stream channel?
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::TimedOut)
    }
}

/// Typed lifecycle state of an inbound peer request (local is receiver).
///
/// Mirrors [`OutboundPeerRequestState`] on the receiver side: the request
/// has been received and later replied to (with any status). The inbound
/// map removes the entry on `Replied`, so the active map only ever holds
/// `Received` — `Replied` surfaces as the effect's `new_state`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[non_exhaustive]
pub enum InboundPeerRequestState {
    /// Request received; receiver has not sent a reply yet.
    #[default]
    Received,
    /// Terminal: receiver has replied with a terminal response. Reported
    /// on the state-change effect only; never stored in the active map.
    Replied,
}

impl InboundPeerRequestState {
    /// Is this a terminal state?
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Replied)
    }
}

/// Machine-owned verdict on the addressee of a response to an inbound peer
/// request (local is receiver).
///
/// A response, progress or terminal, goes only to the request's requester:
/// the verified sender recorded when the request was received
/// ([`crate::handles::PeerInteractionHandle::request_received`]). The
/// generated authority judges the addressee
/// ([`crate::handles::PeerInteractionHandle::resolve_response_addressee`])
/// before any transport, so a refused response reaches no one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PeerResponseAddresseeVerdict {
    /// No inbound request with this id is recorded: never received, already
    /// answered, or received before this session's authority was created.
    UnknownRequest,
    /// The addressee is the request's recorded requester.
    Requester,
    /// The addressee did not send the request.
    NotRequester,
}

/// Machine-owned verdict on the sender of a response to an outbound peer
/// request (local is requester).
///
/// A response frame, progress or terminal, is accepted only from the peer the
/// request was sent to: the addressee recorded when the request was sent
/// ([`crate::handles::PeerInteractionHandle::request_sent`]). Ingress asks
/// the generated authority
/// ([`crate::handles::PeerCommsHandle::resolve_peer_response_sender`]) with
/// the canonical peer id of the frame's verified signer before the frame is
/// queued, so a frame from any other peer is dropped and the request stays
/// open for its addressee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PeerResponseSenderVerdict {
    /// No outbound request with this id is pending: never sent, already
    /// answered, timed out, or sent before this session's authority was
    /// created.
    UnknownRequest,
    /// The signer is the peer the request was sent to.
    Addressee,
    /// The signer is not the peer the request was sent to.
    NotAddressee,
}

/// Who holds an inbound peer interaction's id, as seen by a candidate that
/// arrives under the same id
/// ([`crate::handles::PeerInteractionHandle::resolve_inbound_id_claim`]).
///
/// On the receiving side an id is held by at most one of: an outstanding
/// inbound request, for its recorded requester; a queued plain message's
/// sender record, for that sender; and an answer owed for an input that
/// ended, for the peer it is owed to. The first input to use an id keeps it
/// until its record ends. While a request holds the id, only its requester
/// may send under it again (a redelivery). While a message's sender record
/// or an owed answer holds it, only that peer's own plain message may.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InboundIdClaim {
    /// Nothing holds the id.
    Unclaimed,
    /// The candidate's sender holds the id, and the candidate is one that
    /// peer may send under it again.
    ClaimedBySender,
    /// The id is held and the candidate may not join it: another peer's
    /// request, message or owed answer holds it; or the candidate's own
    /// sender holds it with a message or an owed answer and the candidate is
    /// not that peer's plain message; or the candidate has no admitted
    /// sender. The infallible form
    /// ([`crate::handles::PeerInteractionHandle::inbound_id_claim`]) also
    /// answers this when the machine could not judge. The candidate must not
    /// be admitted.
    ClaimedByAnother,
}

/// How an accepted peer input (a request or a plain message) ended when its
/// receiver's runtime owes the peer that sent it an answer. The answer is a
/// terminal reply "failed" whose `result` carries the outcome
/// ([`Self::answer_result`]).
///
/// # Where a session ends
///
/// An input a committed round of a run had applied is answered, as
/// [`Self::EndedUnfinished`], only when its session ends before it
/// answered. Until then its record stands. These are the runtime's entry
/// points, for such an input.
///
/// Ends of the session. Each makes that input's answer owed and runs the
/// pass that sends what is owed, through the runtime the session's comms
/// drain serves:
///
/// - a retire of the runtime, also one whose later step fails;
/// - the sweep of a retired runtime's pending inputs, once its durable
///   commit has landed, also when a later step of it fails;
/// - a destroy of the runtime, once its durable commit has landed, also
///   when a later step of it fails;
/// - a stop of the runtime that leaves its registration standing;
/// - an unregister of the registration, whose teardown stops the runtime,
///   also the one the runtime starts itself when an executor reports that
///   its session requires teardown and the loop exits.
///
/// Each pass runs in work the runtime owns: a caller that goes away does
/// not stop it. The pass of a destroy and of the sweep is owed where their
/// durable commit lands and runs once. It runs when a step after that
/// commit fails, when the caller is dropped while the destroy or the sweep
/// is in flight or while the pass is sending, and when the destroy's own
/// task ends before it answers. A pass takes its list of what is owed while
/// no end of the session stands between its sweep and its commit, so it
/// sends nothing for an end whose commit is still open. Where the runtime's
/// cleanup runtime could not be started, the pass of a destroy, a sweep or
/// an unregister runs in the future that released it, and one dropped
/// unreleased is not run.
///
/// A mob's retirement of a member ends the member's session through these
/// entry points, and so does a respawn that seats the successor on a new
/// session: a sender reads at such a respawn what it reads at a
/// retirement, and the successor holds none of the retired incarnation's
/// records. A respawn that keeps the member's session retires and destroys
/// no session. It cancels the member's current run, which is no end, then
/// releases the old incarnation's registration by an unregister, the last
/// entry point above, and keeps the session for the successor. Where the
/// session commits each round, that unregister keeps the eligible queued
/// inputs queued for the successor's first wake; every other input ends
/// stopped. A seat session that no build created has no registration, and
/// a mob without a runtime adapter unregisters none: nothing is ended or
/// sent then.
///
/// Not ends of the session. The session lives on and that input's record
/// stands, with nothing owed for it:
///
/// - a reset of the runtime;
/// - the recall of one queued input, which ends that input and no other;
/// - a cancelled run;
/// - a run that was resumed and then failed, which the runtime settles in
///   the process;
/// - the replacement of the runtime's executor;
/// - a recycle of the runtime.
///
/// Ends that answer nothing. No record of the input's sender is left
/// afterwards, so nothing is owed and its sender reads nothing:
///
/// - a degraded reload: a registration that needs a durability reload is
///   discarded with no stop, retire or unregister, and the registration
///   loaded from the store in its place holds none of the records;
/// - a process that restarts or dies;
/// - the archive of a session that has no registration in the process: the
///   retire runs on a registration loaded from the store for the archive,
///   which holds none of the records, and that registration is removed
///   again before the pass, which then sends nothing;
/// - an input that a graceful unregister kept queued for the next start,
///   when that start ends it.
///
/// # What is not promised
///
/// An owed answer is held in memory. It stops being owed when the runtime
/// claims it to send it, before the transport is tried: when the exact
/// cancel of a queued input has ended it, when the input's own end is
/// observed, or in the pass an end of the session runs. Nothing else sends
/// it: a claimed answer's send is tried once, no timer sends what stays
/// owed, and no store holds it. Its delivery is not promised.
///
/// The exact cancel of a queued input sends what the session owes before it
/// resolves the input's waiter, and a retire sends what it made owed before
/// it answers. They and every other end of a session (a stop, an
/// unregister, a destroy, the sweep of a retired runtime) send in work the
/// runtime owns, and their sends are not
/// cut: a pass waits for its sends for its bound and starts no further send
/// after that, so an answer it had not claimed stays owed, while a send it
/// has started stays with its transport until the transport answers: a
/// send to a peer on a socket ends at the send budget of its route (none
/// where the acknowledgement timeout is configured as zero), and a
/// response handed to a peer in the same process waits for room in that
/// peer's queue without a bound of its own, so one waiting task per claimed
/// answer stays while such a peer neither drains its queue nor goes. The
/// bound of a pass is counted from where the pass starts to wait for the
/// session's gate. Every one of these ends
/// answers its caller at the bound of its pass (where the runtime's
/// cleanup runtime could not be started at all, the sends of a pass run in
/// its caller, to their end; the exact cancel, which needs that runtime,
/// fails before any pass, and the send a caller asks for before it takes
/// the wire away does nothing: it ends no marked record and claims no
/// answer, so what is owed stays owed), and a caller that is
/// about to take the wire to the session's peers away has the runtime send
/// what the session still owes and waits for the
/// session's sends in flight first, under a bound of its own: a mob's
/// retirement of a member whose runtime the retiring process itself holds
/// cancels the member's queued inputs this way, detaches the member's
/// ingress, cancels what the member accepted in between, has the runtime
/// send what the session still owes,
/// waits once, both for one bound of its own (a third of a retire's
/// budget), and then
/// removes it from its peers' trust. So an answer is handed to its
/// transport while its sender still accepts the member's frames, unless its
/// send outlasts that wait: it may then meet a peer that drops it, and it
/// is not sent again. For a placed member, whose runtime another host holds,
/// the retirement asks that host to do the same before the trust is removed
/// and waits for its answer under a bound of its own (half of a retire's
/// budget). A host that does not serve that request is not sent it: for a
/// member on such a host, and on a host that does not answer in time, the
/// queued inputs are ended only when the host releases the member at the
/// archive, after the trust is removed, and their answers can still reach
/// nobody. The observer of an input's own
/// end is a task nothing waits for, and it claims before it sends. Its send
/// is counted for the session from before its claim until it returns, as
/// the sends of a pass are, so a caller's wait for the sends in flight
/// covers it. No pass of an end sends the answer for an input that a run
/// had taken when that run was cancelled, or for a recalled input (the
/// run's terminal and the recall end them): the observer does, and it may
/// not have got to them when a caller is about to take the wire away. Such
/// a caller therefore has the
/// runtime send what the session still owes first, through the session's
/// comms runtime, which the caller hands it: the pass of an exact cancel and
/// of a retire sends through the comms runtime the session's comms drain
/// serves, and that drain serves none once the session's peer ingress is
/// detached, so after a detach such a pass sends nothing. What the observer
/// has not claimed is claimed and sent by the caller's pass, and what it
/// has claimed is waited for. The same call first ends the session for the
/// records held marked, so that their answers are owed and sent while the
/// wire stands; it is for a caller that ends the session, and the retire
/// that follows finds no marked record left to end. It never reads what is
/// marked or owed without the session's gate: it waits for a holder of the
/// gate within its caller's bound and, for its pass, within the bound of a
/// pass, and on a session that needs a durability reload such a wait can
/// end at once. Its sends run in work the runtime owns, never in the
/// caller, so a caller's bound drops no claimed send.
///
/// - The pass of a stop, of an unregister, of a destroy and of the sweep of
///   a retired runtime sends in work the runtime owns as well, and its
///   sends are not cut. The end waits for them for up to the bound of a pass
///   and goes on. An answer whose send is in flight then is already claimed:
///   it is not owed any more, its send is not repeated, and the end does not
///   learn whether it reached the peer. Such a send stays with its transport
///   until the transport answers: a send to a peer in the same process whose
///   queue is full waits for room in that queue or for the peer to go, and
///   the end is not held by it. An answer
///   the pass had not reached stays owed and is sent at the next end of the
///   same registration, if one comes. The wait for a change to the session
///   that is under way when the pass starts counts in the bound: a pass
///   that waits past it sends nothing and leaves everything owed as it was.
/// - An input whose run failed and that went back to its lane has not
///   ended, and the peer's record stands. Its delivery has no waiter left
///   to observe a later end: when it ends while its session lives on, its
///   answer is owed and is sent at the session's next end, if one comes.
///   The same holds for an input whose run a store fence gap suspended. Its
///   waiter was answered at the suspension, which is no end, and the run
///   resumes in the same process with the peer's record standing. A run
///   suspended before a round of it committed starts again from its inputs,
///   and a failure of it sends the input back to its lane as an ordinary
///   run's does. A run suspended after a committed round resumes from
///   there, and when it fails its inputs end with it: the answer for one
///   the run had only staged is owed then and is sent at the session's next
///   end, if one comes, and one a committed round had applied keeps its
///   record until the session ends.
/// - A session whose comms drain serves no runtime runs no pass: what is
///   owed stays owed, unsent.
/// - A stop or an unregister that fails still runs its pass. The stop's
///   cleanup runs it whatever the cleanup answered. An unregister that
///   fails after it has stopped the session's comms drain starts its own
///   as it fails, through the runtime that drain served; a retry of that
///   unregister finds the drain's slot empty and sends nothing.
/// - An end whose durable commit does not land sends nothing for the
///   inputs it would have ended: the store holds them as they were, and a
///   registration loaded from it may still run them. A destroy or a sweep
///   of a retired runtime runs no pass then. A stop or an unregister runs
///   one, and on a session that commits to a store the registration, which
///   then needs a durability reload, refuses its claims. A sweep that is
///   refused before it starts (the runtime is not retired, its registration
///   is gone, or the session is degraded) ends no input and runs no pass.
/// - An end whose step fails after its durable commit (the archival of the
///   inputs it ended fails; for a destroy or a sweep also when the
///   session's own transition is not applied, or the publication of those
///   inputs cannot be prepared or fails) has failed, and its pass still
///   runs. Where the archival failed,
///   a session that commits to a store needs a durability reload; having
///   degraded only after a committed end, it still applies the claim of an
///   answer it owes, and no other input, so the pass sends. An answer that
///   pass does not send (its transport refuses it, or the pass's bound is
///   reached first, which its wait for a change to the session that is
///   under way counts in) is discarded with the registration at the reload:
///   no store holds which answers were sent, so the registration loaded in
///   its place cannot owe them again. Where a commit of an unregister after
///   its sweep's commit does not land, the session needs an ordinary
///   durability reload, since a commit of its own is missing: it refuses the
///   pass's claims, nothing is sent though the end is in the store, and the
///   answers are discarded with the registration at the reload.
///
/// A sender that reads nothing has learned nothing about its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerInputEndOutcome {
    /// The receiver accepted the input and ended it before anything took it
    /// up: it was queued and no attempt was counted. It was not processed.
    EndedWithoutRun,
    /// The receiver accepted the input and took it up, and it ended before
    /// a run finished with it. "Took it up" is: a run held it, or an attempt
    /// was counted and it was queued again. An attempt is counted when a
    /// run stages the input and also when its staging is tried and refused,
    /// so no run need have held it. It may have been processed in part.
    ///
    /// An answer is owed only for an input the receiving session can no
    /// longer act on. An input a committed round of a run had applied is in
    /// the session's history: when its run is cancelled and the session
    /// lives on, nothing is owed and the session can still answer it. It is
    /// answered this way only when the session is retired, destroyed or
    /// stopped before it answered.
    EndedUnfinished,
}

/// The `result` object of the answer frame, as it is read back. Only
/// `outcome` is typed; a receiver may send more fields.
#[derive(Deserialize)]
struct PeerInputEndAnswerResult {
    outcome: PeerInputEndOutcome,
}

impl PeerInputEndOutcome {
    /// One sentence for a reader of the answer's `result`: what became of
    /// the input.
    pub fn detail(self) -> &'static str {
        match self {
            Self::EndedWithoutRun => {
                "The receiver accepted this input and then ended it before any run took it. \
                 It was not processed."
            }
            Self::EndedUnfinished => {
                "The receiver accepted this input and took it up, and it ended before a run \
                 finished with it. It may have been processed in part; the receiver's runtime \
                 will not take it up again."
            }
        }
    }

    /// The `result` of the terminal reply "failed" by which a runtime
    /// answers an accepted peer input that ended this way. A requester's
    /// model reads it as the result of its request's reply; for a plain
    /// message the sender's runtime reads `outcome` and tells its model in
    /// its own words.
    pub fn answer_result(self) -> serde_json::Value {
        serde_json::json!({
            "outcome": self,
            "detail": self.detail(),
        })
    }

    /// What the sender's model is told when the peer `addressee` accepted a
    /// plain message from it and the message then ended this way. Each
    /// outcome has words of its own: only an input nothing took up is said
    /// to have ended without a run and unprocessed. The notice names the
    /// addressee, by the label ingress holds for it or, where it has none,
    /// by its peer id, and no interaction id: the sender's machine holds
    /// which send was answered, and the model is told the outcome, not a
    /// handle.
    pub fn message_sender_notice(self, addressee: &str) -> String {
        match self {
            Self::EndedWithoutRun => format!(
                "A message you sent to {addressee} was accepted by its runtime and then \
                 ended without a run. {addressee} did not process it and will not."
            ),
            Self::EndedUnfinished => format!(
                "A message you sent to {addressee} was accepted by its runtime and taken \
                 up there, and it ended before a run finished with it. {addressee} may \
                 have processed it in part; its runtime will not take it up again."
            ),
        }
    }

    /// The outcome an answer frame's `result` names: `Some` only for a JSON
    /// object whose `outcome` is one this version knows. Any other value,
    /// an array included, names none.
    pub fn from_answer_result(result: &serde_json::Value) -> Option<Self> {
        if !result.is_object() {
            return None;
        }
        PeerInputEndAnswerResult::deserialize(result)
            .ok()
            .map(|answer| answer.outcome)
    }
}

/// An answer a runtime owes for an accepted peer input that ended
/// ([`crate::handles::PeerInteractionHandle::end_answer_owed`]): the peer it
/// is owed to, and how the input ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct OwedPeerEndAnswer {
    /// The peer the input came from, as its admission recorded it.
    pub addressee: crate::comms::PeerId,
    /// Which of the two ends it was.
    pub outcome: PeerInputEndOutcome,
}

impl OwedPeerEndAnswer {
    /// The owed answer, member by member. The struct may gain members:
    /// outside this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(addressee: crate::comms::PeerId, outcome: PeerInputEndOutcome) -> Self {
        Self { addressee, outcome }
    }
}

/// Typed lifecycle state of an interaction stream reservation (U6 / dogma #5).
///
/// Authoritative truth for whether a reserved stream channel is still
/// claimable (`Reserved`), live with an attached consumer (`Attached`), or
/// terminal (`Completed`, `Expired`, `ClosedEarly`, `Abandoned`). Lives in the
/// MeerkatMachine DSL's `interaction_streams` substate; the comms runtime's
/// `interaction_stream_registry` projects sender/receiver channels off it,
/// with the invariant "channel live iff `corr_id ∈ interaction_streams`"
/// enforced by the cleanup effect on every terminal transition.
///
/// Unit-variant on purpose — the reason for closing (terminal event,
/// consumer drop, TTL expiry) travels on the typed DSL input that drove the
/// transition, not on the state enum.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[non_exhaustive]
pub enum InteractionStreamState {
    /// Stream reserved at registration; consumer has not attached yet.
    #[default]
    Reserved,
    /// Consumer has attached and is reading events from the channel.
    Attached,
    /// Terminal: a terminal event was delivered through the channel.
    Completed,
    /// Terminal: TTL elapsed without an attach; reservation reaped.
    Expired,
    /// Terminal: consumer dropped the stream before a terminal event.
    ClosedEarly,
    /// Terminal: an explicit typed failure made the stream impossible to use.
    Abandoned,
}

impl InteractionStreamState {
    /// Is this a terminal state — i.e., the stream lifecycle is done and the
    /// shell should drop the associated channel projection?
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Expired | Self::ClosedEarly | Self::Abandoned
        )
    }
}

/// Typed reason an interaction stream was abandoned before normal terminal
/// delivery. This is intentionally distinct from [`InteractionStreamState::Expired`]:
/// expiry proves that the attach TTL elapsed while the stream was still
/// reserved, whereas abandonment records an observed failure.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InteractionStreamAbandonReason {
    /// The outbound transport could not send the interaction.
    #[default]
    SendFailed,
    /// A local or remote admission boundary rejected the interaction.
    AdmissionRejected,
    /// A peer response could not be admitted as a valid response observation.
    ResponseRejected,
    /// A terminal event could not be delivered to the interaction stream.
    TerminalDeliveryFailed,
}

impl InteractionStreamAbandonReason {
    /// Stable public code for this terminal reason.
    pub fn as_code(self) -> &'static str {
        match self {
            Self::SendFailed => "send_failed",
            Self::AdmissionRejected => "admission_rejected",
            Self::ResponseRejected => "response_rejected",
            Self::TerminalDeliveryFailed => "terminal_delivery_failed",
        }
    }
}

impl std::fmt::Display for InteractionStreamAbandonReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corr_id_roundtrip_via_uuid() {
        let id = PeerCorrelationId::new();
        let raw: Uuid = id.into();
        assert_eq!(PeerCorrelationId::from(raw), id);
        assert_eq!(PeerCorrelationId::from_uuid(raw), id);
        assert_eq!(id.as_uuid(), raw);
    }

    #[test]
    fn outbound_terminality_covers_every_terminal_variant() {
        assert!(!OutboundPeerRequestState::Sent.is_terminal());
        assert!(!OutboundPeerRequestState::AcceptedProgress.is_terminal());
        assert!(OutboundPeerRequestState::Completed.is_terminal());
        assert!(OutboundPeerRequestState::Failed.is_terminal());
        assert!(OutboundPeerRequestState::TimedOut.is_terminal());
    }

    #[test]
    fn inbound_terminality_is_replied_only() {
        assert!(!InboundPeerRequestState::Received.is_terminal());
        assert!(InboundPeerRequestState::Replied.is_terminal());
    }
}
