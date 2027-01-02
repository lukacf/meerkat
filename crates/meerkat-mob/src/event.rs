//! Mob events for structural state changes.
//!
//! Events are the source of truth for mob state. The roster is rebuilt by
//! replaying events.

use crate::definition::MobDefinition;
use crate::ids::{
    AgentIdentity, AgentRuntimeId, FenceToken, FlowId, Generation, MobId, ProfileName, RunId,
    StepId,
};
use crate::roster::MobMemberKickoffSnapshot;
use crate::runtime_mode::MobRuntimeMode;
use chrono::{DateTime, Utc};
use meerkat_contracts::wire::supervisor_bridge::{BridgeBootstrapToken, BridgeDirectMemberFence};
use meerkat_core::comms::{PeerName, TrustedPeerDescriptor};
use meerkat_core::event::{AgentEvent, EventEnvelope};
use meerkat_core::service::{MobToolCallerProvenance, OpaquePrincipalToken};
use meerkat_core::types::SessionId;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value;
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Error as IoError, ErrorKind as IoErrorKind};

/// A mob event with metadata assigned by the event store.
#[derive(Debug, Clone, Serialize)]
pub struct MobEvent {
    /// Monotonically increasing cursor assigned by the store.
    pub cursor: u64,
    /// Timestamp when the event was appended.
    pub timestamp: DateTime<Utc>,
    /// Mob this event belongs to.
    pub mob_id: MobId,
    /// Event payload.
    pub kind: MobEventKind,
}

#[derive(Debug, Clone, Deserialize)]
struct MobEventCanonical {
    pub cursor: u64,
    pub timestamp: DateTime<Utc>,
    pub mob_id: MobId,
    pub kind: MobEventKind,
}

impl<'de> Deserialize<'de> for MobEvent {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let canonical = MobEventCanonical::deserialize(deserializer)?;
        Ok(Self {
            cursor: canonical.cursor,
            timestamp: canonical.timestamp,
            mob_id: canonical.mob_id,
            kind: canonical.kind,
        })
    }
}

/// A new event before store assignment (no cursor).
#[derive(Debug, Clone)]
pub struct NewMobEvent {
    /// Mob this event belongs to.
    pub(crate) mob_id: MobId,
    /// Optional timestamp override (primarily for deterministic/backdated tests).
    pub(crate) timestamp: Option<DateTime<Utc>>,
    /// Event payload.
    pub(crate) kind: MobEventKind,
}

#[cfg(any(test, feature = "test-support"))]
impl NewMobEvent {
    /// Test support: a durable event to inject into a mob store.
    pub fn for_test(mob_id: MobId, kind: MobEventKind) -> Self {
        Self {
            mob_id,
            timestamp: None,
            kind,
        }
    }
}

/// A host's record in a mob's journal.
///
/// A mob's journal holds two kinds of row in one cursor sequence: the mob's
/// events ([`MobEvent`]) and records a host writes about the mob. A record
/// is not an event. The event reads (a replay, a poll, an event
/// subscription) do not answer it; it is read with the journal
/// ([`crate::store::MobEventStore::replay_journal`]). Its cursor is the
/// journal's, so the cursors of the events around it are not consecutive.
///
/// A release that does not know a record's kind refuses the mob's store as
/// unreadable and keeps it, as it does for an event kind it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MobJournalRecord {
    /// The record's place in the journal's cursor sequence, assigned by the
    /// store.
    pub cursor: u64,
    /// Timestamp when the record was appended.
    pub timestamp: DateTime<Utc>,
    /// Mob the record is about.
    pub mob_id: MobId,
    /// What is recorded.
    pub kind: MobJournalRecordKind,
}

/// What a [`MobJournalRecord`] records. Non-exhaustive: a later release can
/// record another fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MobJournalRecordKind {
    /// The host keeps the mob past the archive of its owner session: the
    /// owner-archive cleanup the binding owes is cleared.
    ///
    /// This record is a durable projection of
    /// `MobMachineEffect::OwnerArchiveCleanupCleared`. Only the host's
    /// explicit act writes it; nothing writes it at a retire, at a restore
    /// or at an upgrade. Replay feeds it back through
    /// `MobMachineSignal::RecoverOwnerArchiveCleanupCleared`, in journal
    /// order with the mob's events; the restore reads the recovered machine
    /// state, not this record directly.
    MobOwnerArchiveCleanupCleared,
    /// A record of a member's operation owner: the registration of the
    /// session the member reports its dispatched work to ended, the host
    /// released the member from that owner, or an end that was recorded
    /// was not applied ([`MemberOperationOwnerRecord`]).
    ///
    /// This record is the durable projection of the MobMachine effects
    /// `MemberOperationOwnerEndedMarked`, `MemberReleasedFromOperationOwner`
    /// and `MemberOperationOwnerEndedUnmarked`. Its writer appends it before
    /// the act it records is answered. Replay feeds it back, in journal
    /// order with the mob's events, through
    /// `MobMachineSignal::RecoverMemberOperationOwnerEnded`,
    /// `RecoverMemberReleasedFromOperationOwner` and
    /// `RecoverMemberOperationOwnerEndNotApplied`. A release that does not
    /// know this kind refuses the mob's store as unreadable and keeps it. A
    /// build that knows the kind and not a record's word holds the member
    /// the record is about as one whose operation owner ended, or refuses
    /// the store as unreadable where it cannot hold it (the member holds a
    /// recorded release).
    MemberOperationOwnerRecorded(MemberOperationOwnerJournalRecord),
}

/// The stored type tags of the journal's records: a stored row whose kind
/// has one of them is a [`MobJournalRecord`], every other row an event.
#[cfg(not(target_arch = "wasm32"))]
const MOB_JOURNAL_RECORD_TYPES: [&str; 2] = [
    "mob_owner_archive_cleanup_cleared",
    MEMBER_OPERATION_OWNER_RECORD_TYPE,
];

/// The stored type tag of a record of a member's operation owner.
#[cfg(not(target_arch = "wasm32"))]
const MEMBER_OPERATION_OWNER_RECORD_TYPE: &str = "member_operation_owner_recorded";

/// A mob store's journal as one read found it: its events and its records,
/// each in cursor order. The two share one cursor sequence.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MobJournal {
    /// The journal's events, of every mob the store holds.
    pub events: Vec<MobEvent>,
    /// The journal's records, of every mob the store holds.
    pub records: Vec<MobJournalRecord>,
}

impl MobJournal {
    pub(crate) fn new(events: Vec<MobEvent>, records: Vec<MobJournalRecord>) -> Self {
        Self { events, records }
    }
}

/// A new record before store assignment (no cursor).
#[derive(Debug, Clone)]
pub struct NewMobJournalRecord {
    /// Mob the record is about.
    pub(crate) mob_id: MobId,
    /// Optional timestamp override (primarily for deterministic tests).
    pub(crate) timestamp: Option<DateTime<Utc>>,
    /// What is recorded.
    pub(crate) kind: MobJournalRecordKind,
}

#[cfg(any(test, feature = "test-support"))]
impl NewMobJournalRecord {
    /// Test support: a record to inject into a mob store's journal.
    pub fn for_test(mob_id: MobId, kind: MobJournalRecordKind) -> Self {
        Self {
            mob_id,
            timestamp: None,
            kind,
        }
    }
}

/// Backend-neutral transport reference to a mob member.
///
/// Identity (`AgentIdentity`, machine-owned bindings) and transport
/// reachability (session binding / backend peer address + pubkey) are
/// distinct facts. The bridge needs this `pub(crate)` transport carrier to
/// dispatch commands to a member's runtime; it is excluded from the public
/// wire contract — public surfaces use [`AgentIdentity`] and
/// [`AgentRuntimeId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemberRef {
    /// Session-backed member identity for the current bridge binding.
    Session {
        /// Canonical bridge session ID.
        session_id: SessionId,
    },
    /// Backend-provided identity and address (external form).
    BackendPeer {
        /// Backend-unique peer id.
        peer_id: String,
        /// Backend-provided address string.
        address: String,
        /// Ed25519 signing pubkey bytes for the backend peer. This is the
        /// trust subject for comms admission; `peer_id` must derive from it.
        pubkey: [u8; 32],
        /// Optional bootstrap proof for re-establishing supervisor control.
        /// Not serialized on the wire (intentionally elided from `Serialize`
        /// below); kept in memory as a redacting newtype so it does not leak
        /// through `Debug` or `tracing` fields.
        bootstrap_token: Option<BridgeBootstrapToken>,
        /// Optional bridge session binding when this member is bridged to a
        /// local session.
        session_id: Option<SessionId>,
    },
}

impl MemberRef {
    pub(crate) fn from_bridge_session_id(session_id: SessionId) -> Self {
        Self::Session { session_id }
    }

    pub(crate) fn bridge_session_id(&self) -> Option<&SessionId> {
        match self {
            Self::Session { session_id } => Some(session_id),
            Self::BackendPeer { session_id, .. } => session_id.as_ref(),
        }
    }
}

impl Serialize for MemberRef {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Session { session_id } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "session")?;
                map.serialize_entry("bridge_session_id", session_id)?;
                map.end()
            }
            Self::BackendPeer {
                peer_id,
                address,
                pubkey,
                session_id,
                ..
            } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", "backend_peer")?;
                map.serialize_entry("peer_id", peer_id)?;
                map.serialize_entry("address", address)?;
                map.serialize_entry("pubkey", pubkey)?;
                if let Some(session_id) = session_id {
                    map.serialize_entry("bridge_session_id", session_id)?;
                }
                map.end()
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MemberRefDe {
    Session {
        bridge_session_id: SessionId,
    },
    BackendPeer {
        peer_id: String,
        address: String,
        pubkey: [u8; 32],
        #[serde(default)]
        bootstrap_token: Option<BridgeBootstrapToken>,
        #[serde(default)]
        bridge_session_id: Option<SessionId>,
    },
}

impl<'de> Deserialize<'de> for MemberRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match MemberRefDe::deserialize(deserializer)? {
            MemberRefDe::Session { bridge_session_id } => Self::Session {
                session_id: bridge_session_id,
            },
            MemberRefDe::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                bridge_session_id,
            } => Self::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id: bridge_session_id,
            },
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
// v8: `MemberRef` carries the single canonical `bridge_session_id` wire key
// (legacy dual `session_id` spelling removed), `BackendPeer.pubkey` and
// `MemberSpawnedEvent.runtime_mode` are required.
// v9: stored member lifecycle events may carry the internal canonical
// `placed_spawn_id` ABA fence and exact peer endpoints; public event payloads
// still exclude every replay-only field. A stored `MemberSpawned` may also
// carry the internal `kickoff_prompt` of the kickoff its incarnation owes,
// and a dormant seat's `seat_session_unborn` marker with the
// `seat_build_inputs` its first build applies; a reader that predates them
// ignores them. A stored `MemberSpawned` or `MemberSessionBindingRecovered`
// may also carry the internal `identity_entry` origin of an identity entry's
// member (the binding row of a legacy adoption carries it on the unchanged
// session); a reader that predates it ignores it, so the member reads as an
// ordinary member there. An origin token this build does not know is kept as
// stored, and the replay of its row reserves the identity's name as
// unreadable. A stored `MemberRetirementStarted` may also carry the
// internal `rotation` record of the rotation the retirement carries out; a
// reader that predates it ignores it and replays the retirement as a plain
// one. A stored `MemberRetirementStarted` may also carry the internal `cause`
// of an unlisted identity entry's retirement, and a stored `MemberSpawned`
// the internal `history_unavailable` notice of a seat on a fresh session whose
// identity's archived session is gone; a reader that predates them ignores
// them. A stored `MemberRetired` may also carry the internal facts of the
// member lifecycle journal read (`retired_session`, `retired_cause`,
// `retired_entry`, `retired_rotation`), and a stored `MemberSpawned` the
// internal `seat_rotation` and `seat_session`; the replay reads none of
// them, and a reader that predates them ignores them. A cause, a rotation or
// a seat rotation this build cannot read decodes as none, and an entry
// origin it does not know keeps its token. A stored `MemberSpawned` may also
// carry the internal `approval_branch` decision of an approval branch's seat
// (the member's typed creation source); a reader that predates it ignores
// it, and the member reads there as an ordinary member. A stored
// `MemberSpawned` may also carry the internal `dispatch_admission_lineage`
// marker of a member whose lineage runs under a host's tool dispatch
// admission; a reader that predates it ignores it. A stored `MemberSpawned`
// may also carry the internal `kickoff_notices` choice of a member whose
// spawn asked that its kickoff be told to no peer; a reader that predates it
// ignores it and sends that member's kickoff notices. A stored `MemberSpawned`
// may also carry the internal `instruction_lineage_root` of a fork-derived
// member (the first member of its fork family, for operator instructions);
// a reader that predates it ignores it, and the member reads there as one
// that is not fork-derived. A stored `MemberSpawned` may also carry the
// internal `seat_lineage` record of who seated the member; a reader that
// predates it ignores it, and reads the member's seat from the row's older
// members.
const CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION: u32 = 9;

/// A reader that predates first-turn admission must refuse this membership
/// row rather than replay the saved prompt as a direct input.
#[cfg(not(target_arch = "wasm32"))]
const INITIAL_TURN_MEMBERSHIP_VERSION: u32 = 11;

/// An older reader must not ignore a model reset in the otherwise open
/// build inputs. Fence both the rotation intent and the new seat, including
/// a revival after the identity's pending migration has been settled.
#[cfg(not(target_arch = "wasm32"))]
const SELECTED_MODEL_RESET_VERSION: u32 = 12;

#[cfg(not(target_arch = "wasm32"))]
fn stored_mob_event_format_error(message: impl Into<String>) -> serde_json::Error {
    serde_json::Error::io(IoError::new(IoErrorKind::InvalidData, message.into()))
}

/// Typed classification of why a flow run failed, persisted on
/// [`MobEventKind::FlowFailed`].
///
/// The class is derived ONCE from the typed failure (`MobError` /
/// admission outcome) at terminalization time; consumers reason about the
/// failure origin through this enum instead of re-parsing the display
/// `reason` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowFailureClass {
    /// A step turn timed out.
    StepTimeout,
    /// A delegation edge violated the mob topology policy.
    TopologyViolation,
    /// A step output failed schema validation.
    SchemaValidation,
    /// The run was canceled while a step was in flight.
    RunCanceled,
    /// Supervisor escalation itself failed.
    SupervisorEscalation,
    /// A step could not be dispatched to enough targets.
    InsufficientTargets,
    /// A step (dispatch, collection, render, deadline) failed and aborted the
    /// run.
    StepError,
    /// The mob lifecycle rejected the run during admission.
    AdmissionFailed,
    /// Repair fallback for a run already persisted as `Failed` whose original
    /// failure class is no longer reconstructable.
    AlreadyFailed,
    /// An internal runtime fault aborted the run.
    Internal,
}

/// Typed classification of why a flow run terminated in `Canceled`, persisted
/// on [`MobEventKind::FlowCanceled`].
///
/// The class is derived ONCE at terminalization time; consumers reason about
/// the cancellation origin through this enum. Events persisted before the
/// class existed carry no value, so the wire field stays optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowCancelClass {
    /// An explicit cancel command requested this terminal.
    CancelRequested,
    /// Recovery converged a replayed-active run with no surviving execution
    /// custody: the process that was executing the run is gone, and no live
    /// claim could continue it.
    ExecutionCustodyLost,
}

/// Exact controller-side correlation for one remote directed turn. This is
/// the durable recovery carrier for the MobMachine obligation; generation
/// and fence together identify the member authority incarnation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteTurnObligationEvent {
    pub agent_identity: AgentIdentity,
    /// Exact owning member host. Generation/fence are scoped to this host;
    /// an otherwise identical row from a replacement host cannot resolve it.
    #[serde(default)]
    pub host_id: String,
    /// Exact host binding generation under which the member residency was
    /// admitted. A replacement bind may reuse every member-local field.
    #[serde(default)]
    pub host_binding_generation: u64,
    /// Exact host-resident member session addressed by the delivery.
    #[serde(default)]
    pub member_session_id: String,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub dispatch_sequence: u64,
    pub input_id: String,
    pub run_id: RunId,
    pub step_id: StepId,
}

/// Durable controller cleanup custody for one ordinary placed
/// `TurnCompleted` request. The caller promise is volatile; this exact tuple
/// survives until a folded terminal is ACKed or the host certifies that
/// cancellation/no-effect closed the tracked input.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlacedCompletionObligationEvent {
    pub agent_identity: AgentIdentity,
    pub host_id: String,
    pub host_binding_generation: u64,
    pub member_session_id: String,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub dispatch_sequence: u64,
    pub input_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlacedCompletionHostOutcomeEvent {
    InteractionComplete,
    InteractionCallbackPending,
    InteractionFailed { error: String },
}

/// Exact proof that a pending ordinary completion no longer owns a host
/// terminal row. Delivery rejection is admitted only for the typed
/// pre-effect class; the other variants come from the replay-stable tracked
/// cancellation command.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlacedCompletionClosureEvent {
    DeliveryRejected,
    HostNoEffect,
    HostCancelled,
}

/// Exact controller-side custody for one placed autonomous kickoff.
///
/// The prompt itself remains in the private placed-spawn carrier. This
/// token-free structural projection carries only the correlation and
/// residency facts required to recover the MobMachine obligation and to
/// fence a host terminal/ack after controller restart.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlacedKickoffObligationEvent {
    pub agent_identity: AgentIdentity,
    pub host_id: String,
    pub host_binding_generation: u64,
    pub member_session_id: String,
    pub generation: Generation,
    pub fence_token: FenceToken,
    pub input_id: String,
    pub objective_id: meerkat_core::interaction::ObjectiveId,
}

/// Exact host-journal terminal retained independently from the public kickoff
/// lifecycle projection.
///
/// Cancellation can win the user-visible lifecycle race after the host has
/// already produced one of these outcomes. The structural log must therefore
/// persist both facts: the lifecycle snapshot may remain `Cancelled`, while
/// this payload preserves the exact host outcome needed to rebuild ACK custody
/// and accept an idempotent host replay after restart.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlacedKickoffHostOutcomeEvent {
    InteractionComplete,
    InteractionCallbackPending,
    InteractionFailed {
        error: String,
    },
    /// Exact durable host cancel/tombstone authority. Unlike a transport
    /// channel close, this certifies that the tracked input can no longer
    /// produce runtime work for its fenced residency.
    InteractionCancelled,
}

/// Token-free controller authority for one exact host-bind attempt. The
/// bootstrap token is a one-time transport proof and must never enter the
/// structural event log; crash recovery is instead fenced by this canonical
/// descriptor tuple and the monotone binding generation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteHostBindRequestEvent {
    pub host_id: String,
    pub peer_id: String,
    pub signing_key: [u8; 32],
    pub endpoint: String,
    pub authority_epoch: u64,
    pub binding_generation: u64,
    /// Event truth for which disjoint pending region recovery must restore.
    /// Never re-derived from the placement snapshot at restart.
    pub replacement: bool,
}

/// The committed terminal outcome of one fork_off job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ForkJobTerminalEvent {
    /// The job id the forker was given.
    pub job_id: String,
    /// The fork child that ran the job.
    pub child: AgentIdentity,
    /// The forker's session, which the outcome is owed to.
    pub owner_session_id: meerkat_core::SessionId,
    /// The dispatching run's retained work, when its native owner recorded
    /// one; identity only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
    pub status: meerkat_core::event::BackgroundJobTerminalStatus,
    /// The outcome exactly as delivered.
    pub outcome: serde_json::Value,
    /// [`detached_outcome_digest`] of `outcome`, computed once.
    pub result_digest: String,
}

/// The result digest of a detached job's outcome, computed once from the
/// outcome exactly as it is delivered.
pub fn detached_outcome_digest(outcome: &serde_json::Value) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let bytes = serde_json::to_vec(outcome).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    let mut rendered = String::with_capacity("sha256:".len() + digest.len() * 2);
    rendered.push_str("sha256:");
    for byte in digest {
        // Writing to a String is infallible; the formatter error is discarded
        // deliberately rather than unwrapped.
        let _ = write!(rendered, "{byte:02x}");
    }
    rendered
}

/// Structural event kinds covering all mob state transitions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MobEventKind {
    /// Mob was created with the given definition.
    MobCreated {
        /// Full mob definition (serializable form, excluding runtime-only state).
        definition: Box<MobDefinition>,
    },
    /// MobMachine-authorized replacement of the durable definition authority.
    ///
    /// The epoch is a strict successor of the preceding `MobCreated` (epoch 1)
    /// or `MobDefinitionUpdated` event. The spec store is a recoverable
    /// projection of this event, never an independent authority.
    MobDefinitionUpdated {
        /// Monotonic definition authority epoch.
        epoch: u64,
        /// Full replacement definition.
        definition: Box<MobDefinition>,
    },
    /// Generated MobMachine owner bridge-session binding for the mob.
    ///
    /// This event is a durable projection of `MobMachineEffect::OwnerBridgeSessionBound`.
    /// Replay feeds it back through `MobMachineSignal::RecoverOwnerBridgeSession`;
    /// cleanup and implicit-mob admission must read the recovered machine state,
    /// not this event payload directly.
    MobOwnerBridgeSessionBound {
        bridge_session_id: SessionId,
        destroy_on_owner_archive: bool,
        implicit_delegation_mob: bool,
    },
    /// Mob reached terminal completed state.
    MobCompleted,
    /// Mob destroy was admitted and is retaining authority until cleanup finishes.
    MobDestroying,
    /// Destroy finished member/runtime cleanup and is finalizing durable storage.
    ///
    /// This marker is a crash-recovery fence: if runtime metadata was scrubbed
    /// but the event log was not yet cleared, resume must not recreate
    /// supervisor authority as though the mob were still live.
    MobDestroyStorageFinalizing,
    /// Mob was reset to initial running state (all members retired, events cleared).
    MobReset,
    // ---------------------------------------------------------------
    // Identity-native lifecycle events (0.6)
    // ---------------------------------------------------------------
    /// A member was spawned with identity-native metadata.
    ///
    /// Replaces `MeerkatSpawned` in the public contract. Carries
    /// [`AgentIdentity`], [`Generation`], [`FenceToken`], and
    /// [`AgentRuntimeId`] instead of [`AgentIdentity`] / `MemberRef`.
    ///
    /// Unlike the other `Member*` variants which use inline struct fields,
    /// this variant wraps a named [`MemberSpawnedEvent`] struct. The reason
    /// is load-bearing and not cosmetic: [`MemberSpawnedEvent`] carries
    /// `#[serde(skip)]` bridge-member, placed-carrier, and exact peer-endpoint
    /// fields used by in-crate event replay (see
    /// `encode_stored_mob_event` / `decode_stored_mob_event`) that is
    /// deliberately omitted from the public wire shape. A named struct
    /// keeps the internal replay facts, their `#[serde(skip)]` attributes,
    /// and the constructor/`with_*` helpers self-contained. Inline variant
    /// fields would force the replay plumbing into this enum and leak
    /// "shell owns mechanics, not meaning" internal state into the public
    /// event contract. Finding A6 (DELETE_ME) flagged the shape difference;
    /// the difference is intentional and regression-pinned by
    /// `member_spawned_public_wire_shape_excludes_internal_replay_metadata`.
    MemberSpawned(MemberSpawnedEvent),
    /// Retirement was admitted but has not completed its routed runtime and
    /// critical archival work yet.
    ///
    /// This durable retry anchor deliberately does not remove the member from
    /// the roster projection. Replay restores the MobMachine `Retiring` marker
    /// and exact session correlation; only a later [`Self::MemberRetired`]
    /// event closes membership.
    MemberRetirementStarted {
        /// Stable member identity.
        agent_identity: AgentIdentity,
        /// Composite runtime identity for this generation.
        agent_runtime_id: AgentRuntimeId,
        /// Generation whose retirement is in flight.
        generation: Generation,
        /// Profile name of the retiring member.
        role: ProfileName,
        /// Session binding released by the retirement, when applicable.
        releasing: Option<SessionId>,
        /// Session targeted by the routed runtime-retire request.
        session_id: Option<SessionId>,
        /// Exact comms endpoint for the retiring runtime, retained until the
        /// terminal `MemberRetired` event. Cold cleanup uses this descriptor
        /// to remove reciprocal trust without reviving or re-identifying the
        /// retired runtime. Older journals may omit it.
        #[serde(skip, default)]
        retiring_peer_endpoint: Option<TrustedPeerDescriptor>,
        /// Respawn-only durability bit: retain the MobMachine-owned desired
        /// topology while the old incarnation is terminal and the replacement
        /// has not committed yet. Ordinary retire/destroy leaves this false.
        #[serde(skip, default)]
        preserve_machine_topology: bool,
        /// The rotation this retirement carries out (a reset, a deletion, a
        /// same-session successor): its target, its next session and
        /// endpoint, and what its next incarnation is seated with. Replay
        /// records the rotation again, so the restarted mob finishes it with
        /// no host record. Stored only by the internal event codec; a reader
        /// that predates it ignores it and replays the retirement as a plain
        /// one, and journals written before it decode it as absent.
        #[serde(skip, default)]
        rotation: Option<Box<crate::runtime::MemberRotationRecord>>,
        /// Why the retirement started, when it is recorded: the declared
        /// apply's seal unlisted the member's identity entry
        /// ([`crate::runtime::MemberRetirementCause::Unlisted`]), or a host's
        /// adoption took the entry over
        /// ([`crate::runtime::MemberRetirementCause::HostAdopted`]), so the
        /// end of the retirement ends the entry. Replay marks the entry again
        /// (`RecoverIdentityEntryRetiring`, `RecoverIdentityEntryAdopting`).
        /// Stored only by the internal event codec; a reader that predates it
        /// ignores it and replays the retirement as one the seal did not
        /// start, and journals written before it decode it as absent.
        #[serde(skip, default)]
        cause: Option<crate::runtime::MemberRetirementCause>,
    },
    /// A peer-only member runtime has acknowledged retirement, while
    /// supervisor revocation and terminal member archival are still pending.
    /// This exact runtime-scoped checkpoint makes the sequence crash-safe: a
    /// retry revokes directly instead of re-authorizing or re-retiring it.
    RemoteMemberRuntimeRetired {
        agent_identity: AgentIdentity,
        agent_runtime_id: AgentRuntimeId,
        fence_token: FenceToken,
        generation: Generation,
    },
    /// A peer-only member's exact supervisor binding has acknowledged
    /// revocation. Once durable, cleanup retries never contact the remote
    /// runtime again; they finish local trust removal and terminal archival.
    RemoteMemberSupervisorRevoked {
        agent_identity: AgentIdentity,
        agent_runtime_id: AgentRuntimeId,
        fence_token: FenceToken,
        generation: Generation,
    },
    /// A member was retired.
    ///
    /// Identity-native replacement for `MeerkatRetired`.
    MemberRetired {
        /// Stable member identity.
        agent_identity: AgentIdentity,
        /// Generation at time of retirement.
        generation: Generation,
        /// Profile name of the retired member.
        role: ProfileName,
        /// Whether the retirement archived the member's session (its
        /// disposal was Archived). Replay records an identity entry's
        /// archived session only then, as the live end of the retirement
        /// does. Stored only by the internal event codec; a reader that
        /// predates it ignores it, and a journal written before it decodes it
        /// as false.
        #[serde(skip, default)]
        session_archived: bool,
        /// What the row records for the member lifecycle journal read
        /// ([`crate::MemberLifecycleEvent::Retired`]): the retired
        /// incarnation's session, the identity entry it was the member of,
        /// why it ended and the rotation whose terminal step retired it. The
        /// replay reads none of it. Stored only by the internal event codec;
        /// a reader that predates it ignores it, and a journal written before
        /// it decodes it as absent.
        #[serde(skip, default)]
        facts: MemberRetiredFacts,
    },
    /// A respawn attempt terminally abandoned the topology preserved for the
    /// retired incarnation.
    ///
    /// The public event identifies the abandoned member generation. Exact
    /// runtime/fence correlation is replay-only metadata carried by the
    /// internal stored-event codec.
    RespawnTopologyAbandoned {
        /// Stable identity whose preserved respawn topology was abandoned.
        agent_identity: AgentIdentity,
        /// Retired generation whose preserved topology was abandoned.
        generation: Generation,
        /// Exact retired runtime id used by recovery correlation.
        #[serde(skip, default)]
        agent_runtime_id: Option<AgentRuntimeId>,
        /// Exact retired fence token used by recovery correlation.
        #[serde(skip, default)]
        fence_token: Option<FenceToken>,
    },
    /// A member was reset to a new generation.
    ///
    /// Preserves the [`AgentIdentity`] but advances the [`Generation`]
    /// counter and issues a new [`FenceToken`] and [`AgentRuntimeId`].
    MemberReset {
        /// Stable member identity (unchanged across reset).
        agent_identity: AgentIdentity,
        /// Previous generation before reset.
        previous_generation: Generation,
        /// New generation after reset.
        new_generation: Generation,
        /// New fence token for the reset incarnation.
        fence_token: FenceToken,
        /// New composite runtime id.
        agent_runtime_id: AgentRuntimeId,
    },

    /// A session-backed member's durable bridge-session binding was recovered.
    ///
    /// Replay feeds this through `MobMachineSignal::RecoverMemberSessionBinding`
    /// and updates the roster read model. The MobMachine remains the behavior
    /// authority; this event is the crash-recovery fact that preserves a
    /// machine-authorized rebind across the next process restart.
    MemberSessionBindingRecovered(MemberSessionBindingRecoveredEvent),

    /// A fork_off job reached its terminal outcome. Recorded once, before the
    /// child is retired and before the outcome is delivered, so the outcome
    /// survives the child and the process; it is the committed record a
    /// governed completion is confirmed against. Not a MobMachine fact: it is
    /// replayed into the fork job projection only.
    ForkJobTerminal(ForkJobTerminalEvent),

    /// Kickoff state for an existing member changed.
    MemberKickoffUpdated {
        /// Member whose kickoff state changed.
        member: AgentIdentity,
        /// Current kickoff snapshot.
        kickoff: MobMemberKickoffSnapshot,
    },
    /// Durable authority binding for the lead allowed to conclude an objective.
    ObjectiveOwnerBound {
        owner: AgentIdentity,
        objective_id: meerkat_core::interaction::ObjectiveId,
    },
    /// Lead explicitly concluded the durable kickoff objective.
    ObjectiveConcluded {
        member: AgentIdentity,
        objective_id: meerkat_core::interaction::ObjectiveId,
        outcome: String,
    },
    /// A committed operator-instruction write: the slot's record at its
    /// revision and the mob's generation after it. Stored at mob event
    /// schema [`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`];
    /// replay feeds it to MobMachine through `RecoverOperatorInstruction`.
    OperatorInstructionCommitted(crate::operator_instruction::OperatorInstructionCommittedEvent),
    /// The member targets one delivery wave recorded. Stored at mob event
    /// schema [`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`];
    /// replay feeds it to MobMachine through `RecordMemberInstructionTarget`.
    MemberInstructionTargetsRecorded(
        crate::operator_instruction::MemberInstructionTargetsRecordedEvent,
    ),
    /// Bidirectional wiring edge established between two local members.
    ///
    /// DSL-emit-driven observability: the shell records this variant on
    /// successful `MobMachineInput::WireMembers` acceptance, mirroring the
    /// DSL's `EmitWiringLifecycleNotice { kind: Wired, edge }` effect. The
    /// DSL authority (`wiring_edges` in `MobMachine`) is the single source
    /// of truth; this event is observability only, never authority.
    ///
    /// Fields use the normalized `(a, b)` edge ordering (`a <= b`) produced
    /// by `WiringEdge::new`, so equal edges yield equal events regardless
    /// of caller argument order.
    MembersWired {
        /// First member of the edge (lexicographically smaller identity).
        a: AgentIdentity,
        /// Second member of the edge.
        b: AgentIdentity,
    },
    /// Multiple bidirectional wiring edges were established between local members.
    ///
    /// This is the compact projection event for batch topology materialization.
    /// MobMachine still owns the canonical `wiring_edges` graph; the event is
    /// replay data for roster/read-model consumers.
    MembersWiredBatch {
        /// Normalized `(a, b)` member edges admitted by the MobMachine authority.
        edges: Vec<MemberWireEdge>,
    },
    /// Bidirectional wiring edge removed between two local members.
    ///
    /// DSL-emit-driven observability counterpart of [`Self::MembersWired`].
    /// Emitted by the shell on successful `MobMachineInput::UnwireMembers`
    /// acceptance, mirroring `EmitWiringLifecycleNotice { kind: Unwired }`.
    /// Uses the same normalized `(a, b)` edge ordering.
    MembersUnwired {
        /// First member of the edge (lexicographically smaller identity).
        a: AgentIdentity,
        /// Second member of the edge.
        b: AgentIdentity,
    },
    /// A local member was wired to an external trusted peer.
    ///
    /// Restored post-#31 D-external-peer: external peer wiring carries the
    /// full [`TrustedPeerDescriptor`] through the event log so roster
    /// projection and resume can reinstate trust without consulting any
    /// live comms runtime. `local` is the local session-backed member that
    /// initiated the wire; `spec` is the full descriptor used to install
    /// trust on the local's session comms runtime.
    ExternalPeerWired {
        /// Local member that initiated the wire.
        local: AgentIdentity,
        /// Full trusted peer descriptor installed as trust on the local
        /// member's comms runtime.
        spec: TrustedPeerDescriptor,
    },
    /// A local member was unwired from a previously-wired external peer.
    ///
    /// Restored post-#31 D-external-peer: companion of
    /// [`Self::ExternalPeerWired`]. `peer_name` is the canonical
    /// [`PeerName`] of the external peer, matching the
    /// [`TrustedPeerDescriptor::name`] of the previously-wired descriptor.
    ExternalPeerUnwired {
        /// Local member that initiated the unwire.
        local: AgentIdentity,
        /// Canonical name of the external peer removed from local trust.
        peer_name: PeerName,
    },
    /// Flow run started.
    FlowStarted {
        run_id: RunId,
        flow_id: FlowId,
        params: serde_json::Value,
    },
    /// Flow run completed.
    FlowCompleted {
        run_id: RunId,
        flow_id: FlowId,
        /// Typed flow outputs captured at completion time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<serde_json::Value>,
    },
    /// Flow run failed.
    FlowFailed {
        run_id: RunId,
        flow_id: FlowId,
        /// Typed classification of the failure origin. Consumers reason about
        /// the failure class through this enum; `reason` is display detail.
        cause: FlowFailureClass,
        reason: String,
    },
    /// Flow run canceled.
    FlowCanceled {
        run_id: RunId,
        flow_id: FlowId,
        /// Typed classification of the cancellation origin. Absent on events
        /// persisted before the class existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<FlowCancelClass>,
    },
    /// Per-target step dispatch event.
    StepDispatched {
        run_id: RunId,
        step_id: StepId,
        target: AgentRuntimeId,
    },
    /// Per-target successful completion event.
    StepTargetCompleted {
        run_id: RunId,
        step_id: StepId,
        target: AgentRuntimeId,
        /// Replay-complete per-target value. Present for remote flow-turn
        /// receipts; legacy/local notices may omit it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<serde_json::Value>,
        /// Present only for a remote directed turn. Its durable append is the
        /// pending -> committed custody boundary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_turn_obligation: Option<RemoteTurnObligationEvent>,
    },
    /// Per-target failure event.
    StepTargetFailed {
        run_id: RunId,
        step_id: StepId,
        target: AgentRuntimeId,
        reason: String,
        /// Present only for a remote directed turn. Failure, timeout,
        /// cancellation, and retry terminals all commit the exact obligation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_turn_obligation: Option<RemoteTurnObligationEvent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_report: Option<meerkat_core::event::AgentErrorReport>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<meerkat_core::event::TurnErrorMetadata>,
    },
    /// Durable record-before-send carrier for controller custody.
    RemoteTurnObligationRecorded {
        obligation: RemoteTurnObligationEvent,
    },
    /// The exact host terminal has been safely folded and the machine moved
    /// it from committed into resolved/ACK-pending custody.
    RemoteTurnOutcomeResolved {
        obligation: RemoteTurnObligationEvent,
    },
    /// A successful poll response proved that the host applied the exact ACK.
    RemoteTurnOutcomeAcknowledged {
        obligation: RemoteTurnObligationEvent,
    },
    /// Host release/superseding materialization or an authenticated exact
    /// tracked-input cancellation closed the host key, so controller custody
    /// may be disposed without a turn-outcome ACK.
    RemoteTurnOutcomeDisposed {
        obligation: RemoteTurnObligationEvent,
    },
    /// Durable Stop origin barrier. New SubmitWork admission remains closed
    /// across retryable Stop results and controller restart until Resume.
    PlacedCompletionLifecycleQuiesceStarted {
        intent: crate::machines::mob_machine::PlacedCompletionLifecycleIntentKind,
    },
    /// All Stop consequences completed and MobMachine may be reconstructed in
    /// `Stopped`. A preceding Stop-intent marker alone means retryable Stop is
    /// still in progress and must never be mistaken for this terminal fact.
    MobStopped,
    /// A non-terminal member-retirement drain completed. New work may be
    /// originated again only after this durable close marker is committed.
    PlacedCompletionLifecycleQuiesceEnded {
        intent: crate::machines::mob_machine::PlacedCompletionLifecycleIntentKind,
    },
    /// Record-before-send carrier for an ordinary placed TurnCompleted call.
    PlacedCompletionObligationRecorded {
        obligation: PlacedCompletionObligationEvent,
    },
    /// The volatile caller deadline elapsed (or cold recovery found no
    /// promise); exact host cancellation must continue independently.
    PlacedCompletionCancellationRequested {
        obligation: PlacedCompletionObligationEvent,
    },
    /// Exact folded host terminal; remains ACK-pending in MobMachine state.
    PlacedCompletionOutcomeResolved {
        obligation: PlacedCompletionObligationEvent,
        outcome: PlacedCompletionHostOutcomeEvent,
    },
    /// Typed pre-effect rejection or exact host cancellation/no-effect proof.
    PlacedCompletionOutcomeClosed {
        obligation: PlacedCompletionObligationEvent,
        closure: PlacedCompletionClosureEvent,
    },
    /// A successful member-events poll proved application of the exact ACK.
    PlacedCompletionOutcomeAcknowledged {
        obligation: PlacedCompletionObligationEvent,
    },
    /// Host release/rematerialization pruned the row before member custody
    /// was removed.
    PlacedCompletionOutcomeDisposed {
        obligation: PlacedCompletionObligationEvent,
    },
    /// Record-before-send projection for a placed autonomous kickoff. The
    /// replay-complete prompt remains private in the placed-spawn carrier.
    PlacedKickoffObligationRecorded {
        obligation: PlacedKickoffObligationEvent,
    },
    /// The exact retained host terminal was durably applied to kickoff state;
    /// the obligation remains ACK-pending until the host confirms pruning.
    PlacedKickoffOutcomeResolved {
        obligation: PlacedKickoffObligationEvent,
        outcome: PlacedKickoffHostOutcomeEvent,
        kickoff: MobMemberKickoffSnapshot,
    },
    /// An authenticated/pre-effect rejection proved the tracked interaction
    /// was never admitted, so the kickoff can fail without host ACK custody.
    PlacedKickoffRejectedNoEffect {
        obligation: PlacedKickoffObligationEvent,
        error: String,
        kickoff: MobMemberKickoffSnapshot,
    },
    /// A successful member-events poll proved the host applied the exact ACK.
    PlacedKickoffOutcomeAcknowledged {
        obligation: PlacedKickoffObligationEvent,
    },
    /// Exact host release/rematerialization proved the journal row was pruned,
    /// allowing teardown to dispose custody without observing an ACK.
    PlacedKickoffOutcomeDisposed {
        obligation: PlacedKickoffObligationEvent,
    },
    /// Authenticated exact host release terminal; matching host rows cannot
    /// reappear after this carrier.
    RemoteMemberReleaseConfirmed {
        agent_identity: AgentIdentity,
        host_id: String,
        member_session_id: String,
        generation: Generation,
        fence_token: FenceToken,
    },
    /// Durable pre-send anchor for one exact controller-to-host bind attempt.
    RemoteHostBindStarted {
        operation_id: String,
        request: RemoteHostBindRequestEvent,
    },
    /// Authenticated canonical BindHost ACK. The full token-free authority
    /// record is sufficient to reconstruct local Bound truth after a crash;
    /// every field must match the Started request where the shapes overlap.
    RemoteHostBindConfirmed {
        operation_id: String,
        authority: crate::store::MobHostAuthorityRecord,
    },
    /// Local authority row and MobMachine bind commit both completed.
    RemoteHostBindCompleted {
        operation_id: String,
        host_id: String,
        authority_epoch: u64,
        binding_generation: u64,
    },
    /// A before-send failure or authenticated pre-persistence rejection
    /// proved that the Started attempt had no remote effect.
    RemoteHostBindAbortedNoEffect {
        operation_id: String,
        host_id: String,
        authority_epoch: u64,
        binding_generation: u64,
    },
    /// Durable intent/retry anchor for one host-binding revoke operation.
    /// The operation id distinguishes repeated revoke/rebind cycles at the
    /// same supervisor epoch.
    RemoteHostRevokeStarted {
        operation_id: String,
        host_id: String,
        epoch: u64,
        binding_generation: u64,
    },
    /// Authenticated host-wide revoke terminal (including authenticated
    /// NotBound convergence), bound to the exact local retry operation.
    RemoteHostRevokeConfirmed {
        operation_id: String,
        host_id: String,
        epoch: u64,
        binding_generation: u64,
    },
    /// Local host-authority deletion and MobMachine RevokeHost transition
    /// completed for the exact durable operation.
    RemoteHostRevokeCompleted {
        operation_id: String,
        host_id: String,
        epoch: u64,
        binding_generation: u64,
    },
    /// Aggregate step completion event.
    StepCompleted { run_id: RunId, step_id: StepId },
    /// Aggregate step failure event.
    StepFailed {
        run_id: RunId,
        step_id: StepId,
        reason: String,
    },
    /// Step skipped event.
    StepSkipped {
        run_id: RunId,
        step_id: StepId,
        reason: String,
    },
    /// Topology violation event.
    TopologyViolation {
        from_role: ProfileName,
        to_role: ProfileName,
    },
    /// Supervisor escalation event.
    SupervisorEscalation {
        run_id: RunId,
        step_id: StepId,
        escalated_to: AgentIdentity,
    },
    /// A supervisor escalation the machine decided on could not be carried out.
    ///
    /// Provenance/audit only. It records that the shell failed to deliver an
    /// escalation MobMachine asked for; it never reclassifies the run. A
    /// tolerated failure under `failure_policy: continue` keeps its Completed
    /// terminal class even when its escalation cannot be delivered, because
    /// failing to execute the machine's decision is not the machine deciding
    /// the run failed.
    SupervisorEscalationFailed {
        run_id: RunId,
        step_id: StepId,
        reason: String,
    },
    /// An orchestrator resume notification that a resume (a cold resume, or
    /// the lift of a stopped mob) handed to the actor's lifecycle owner did
    /// not deliver.
    ///
    /// Diagnostic only: the mob keeps running and its phase is unchanged.
    /// `member_id` and `session_id` name the exact notification target the
    /// resume planned; `reason` is the delivery failure. It is final: it is
    /// recorded once the notification's runtime input has failed terminally,
    /// after the runtime's bounded retries, and never for a notification a
    /// retry delivers. A retried input whose session stops progressing (no
    /// run holds the input, it gains no attempt, and the session runs no
    /// turn, for a whole check period) is reported with the failed
    /// attempt. Only the in-process lifecycle task waiting for the input
    /// records it, so a crash between the first failed attempt and the
    /// input's terminal loses the event.
    OrchestratorResumeNotificationFailed {
        member_id: AgentIdentity,
        session_id: SessionId,
        reason: String,
    },
    /// Dispatcher-owned projection of a successful operator mutation/control action.
    ///
    /// This event is provenance/audit only. It is never authorization truth.
    OperatorActionRecorded {
        tool_name: String,
        principal_token: OpaquePrincipalToken,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_provenance: Option<MobToolCallerProvenance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audit_invocation_id: Option<String>,
    },
}

/// Normalized local-member wiring edge carried by compact topology events.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberWireEdge {
    /// First member of the edge (lexicographically smaller identity).
    pub a: AgentIdentity,
    /// Second member of the edge.
    pub b: AgentIdentity,
}

/// An agent event attributed to a specific mob member.
///
/// Wraps the full [`EventEnvelope<AgentEvent>`] to preserve event metadata
/// (`event_id`, `source_id`, `seq`, `mob_id`, `timestamp_ms`) without
/// information loss. Used by the mob event bus to tag session-level events
/// with mob-level attribution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttributedEvent {
    /// Identity-native runtime ID of the member that produced this event.
    pub source: AgentRuntimeId,
    /// Fence token for the emitting incarnation.
    pub source_fence_token: FenceToken,
    /// Profile name (role) of the source member.
    pub role: ProfileName,
    /// The original enveloped agent event from the session stream.
    pub envelope: EventEnvelope<AgentEvent>,
}

/// How the incarnation admits its recorded first message. Older records
/// contain a direct input; only a spawned initial turn uses member dispatch.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RecordedKickoffPrompt {
    Direct(meerkat_core::types::ContentInput),
    InitialTurn(meerkat_core::types::ContentInput),
}

impl RecordedKickoffPrompt {
    pub(crate) fn content(&self) -> &meerkat_core::types::ContentInput {
        match self {
            Self::Direct(prompt) | Self::InitialTurn(prompt) => prompt,
        }
    }
}

/// Public identity-native member spawn payload.
///
/// The bridge/session carrier and exact generation-scoped peer endpoint are
/// kept as crate-internal replay metadata only; they are intentionally not
/// serialized on the public event surface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemberSpawnedEvent {
    /// Runtime-issued immutable creation identity and ancestry.
    #[serde(default)]
    pub creation: crate::MemberCreationRecord,
    /// Stable member identity.
    pub agent_identity: AgentIdentity,
    /// Generation counter (0 for initial spawn).
    pub generation: Generation,
    /// Fence token for stale-command rejection.
    pub fence_token: FenceToken,
    /// Composite runtime id.
    pub agent_runtime_id: AgentRuntimeId,
    /// Profile name used to spawn.
    pub role: ProfileName,
    /// Runtime mode for this spawned member.
    pub runtime_mode: MobRuntimeMode,
    /// Application-defined labels for this member.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Per-spawn effective profile override (from `SpawnTooling::Profile`
    /// resolution) active at spawn. Durable so roster replay repopulates
    /// `RosterEntry.effective_profile_override` across process restarts;
    /// `None` means the definition profile keyed by `role` is authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_profile_override: Option<crate::profile::Profile>,
    /// Field-scoped model override, reapplied over the current definition
    /// profile on every materialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_model_override: Option<String>,
    /// Typed continuity evidence emitted at spawn finalization.
    #[serde(default, skip_serializing_if = "crate::event::is_ephemeral_continuity")]
    pub continuity_intent: crate::runtime::SpawnContinuityIntent,
    /// The member whose own turn created this one (the `fork_off` source).
    /// Durable ownership provenance: the spawner may observe and retire this
    /// member without manage scope over the mob. Journals written before this
    /// field decode it as absent, which grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<AgentIdentity>,
    /// Durable record of the fork_off job this member was created to run,
    /// used to re-deliver its outcome after a restart. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_job: Option<crate::runtime::ForkJobRecord>,
    /// The member (and its session) this member's transcript was forked
    /// from, for a member seated with its source's build inheritance: a
    /// `fork_off` child, a child of `MobHandle::fork_member`,
    /// `fork_member_then_run_bounded` or `fork_member_then_run_detached`, or a
    /// local temporary-council participant. A live-delegation worker
    /// (`MobHandle::fork_member_at_turn_boundary`), a host-owned council
    /// participant and a respawn successor of a fork child do not carry it.
    /// Every rebuild of the member carries it as its build's `fork_source`,
    /// so a restarted, resumed or revived fork is built as its source, like
    /// its first build. Journals written before this field decode it as
    /// absent: such a member rebuilds as it did before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_source: Option<meerkat_core::ForkBuildSource>,
    /// Where the fork-derived member's seated per-spawn overlay came from:
    /// its source's retained overlay (`source`, the default, omitted when
    /// serialized) or the fork caller's own (`caller`). The overlay itself is
    /// process-local; after a restart or explicit resume this decides where it
    /// is re-derived from. Meaningful only with `fork_source`.
    #[serde(
        default,
        skip_serializing_if = "crate::runtime::ForkOverlayOrigin::is_source"
    )]
    pub fork_overlay: crate::runtime::ForkOverlayOrigin,
    /// Whether the mob definition's wiring rules apply to this member (see
    /// [`crate::DefinitionWiring`]). Replay records an exempt member in
    /// MobMachine again, so no later seat is wired to it by those rules, and
    /// the member's respawn keeps it. The default (`applies`) is omitted when
    /// serialized, and journals written before this field decode it as
    /// `applies`.
    #[serde(default, skip_serializing_if = "crate::DefinitionWiring::is_applies")]
    pub definition_wiring: crate::DefinitionWiring,
    /// Bridge-internal member reference needed for event replay.
    /// Not part of the public identity-native contract.
    #[serde(skip, default)]
    pub(crate) bridge_member_ref: Option<MemberRef>,
    /// Exact sealed identity authority that authorized this realization.
    ///
    /// This is replay-only provenance, not public event material. Older
    /// journals decode it as absent and therefore classify as divergent from
    /// a current identity intent instead of being assumed to match.
    #[serde(skip, default)]
    pub(crate) identity_intent_authority_digest: Option<String>,
    /// Controller-minted id of the canonical placed-spawn carrier.
    ///
    /// Like `bridge_member_ref`, this is stored only by the internal event
    /// codec and is deliberately absent from the public event contract.
    #[serde(skip, default)]
    pub(crate) placed_spawn_id: Option<crate::ids::PlacedSpawnId>,
    /// Exact comms endpoint bound to this spawned runtime generation.
    ///
    /// MobMachine owns the live endpoint map. This replay-only journal fact
    /// restores that already-authoritative state after a cold restart, before
    /// broken-member retirement needs to remove reciprocal trust. It is
    /// optional so journals written before endpoint persistence stay readable.
    #[serde(skip, default)]
    pub(crate) member_peer_endpoint: Option<TrustedPeerDescriptor>,
    /// Exact V5 peer-only runtime/session fence returned by `BindMember`.
    /// This is replay-only effect authority and never appears on public mob
    /// event surfaces.
    #[serde(skip, default)]
    pub(crate) direct_member_fence: Option<BridgeDirectMemberFence>,
    /// The prompt of the kickoff this incarnation owes, when its spec named
    /// one: a rotation records the next incarnation's kickoff pending
    /// (`MemberKickoffUpdated`), and the kickoff runs this prompt once the
    /// incarnation is live, in this process or after a restart. Absent, an
    /// owed kickoff runs the role's fallback prompt. Stored only by the
    /// internal event codec, like `bridge_member_ref`; journals written
    /// before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) kickoff_prompt: Option<RecordedKickoffPrompt>,
    /// Whether this row seats a fresh member whose session does not exist
    /// yet: a dormant seat creates nothing, and the member's first wake
    /// creates its session through the spawn provision path, with the host's
    /// registration hook. Replay restores MobMachine's fact from it; the
    /// first wake's [`MemberSessionBindingRecoveredEvent`] (marked born)
    /// clears it durably. Stored only by the internal event codec; journals
    /// written before it decode it as `false`.
    #[serde(skip, default)]
    pub(crate) seat_session_unborn: bool,
    /// The build inputs this row's unborn seat carries to the member's first
    /// build ([`crate::runtime::SeatBuildInputs`]): a seat builds nothing, so
    /// its first build applies them, as a spawn of the seat's spec would. The
    /// born row clears them. Stored only by the internal event codec;
    /// journals written before it decode them as absent.
    #[serde(skip, default)]
    pub(crate) seat_build_inputs: Option<crate::runtime::SeatBuildInputs>,
    /// The identity entry this incarnation is the member of, when it is one:
    /// the origin MobMachine recorded for it (`identity_entry_origins`) in
    /// the step that seated it. Replay records the entry again
    /// (`RecoverIdentityEntry`). Stored only by the internal event codec; a
    /// reader that predates it ignores it, and journals written before it
    /// decode it as absent.
    #[serde(skip, default)]
    pub(crate) identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
    /// The stored origin token of this row's identity entry when this build
    /// does not know it (a row a later release wrote): the replay reserves
    /// the identity's name as unreadable, and the internal codec writes the
    /// token back as it was stored.
    #[serde(skip, default)]
    pub(crate) unknown_identity_entry: Option<String>,
    /// The role the session this row seats its member on was last built
    /// under, when the member takes another role there: a same-session
    /// successor's declared role migration
    /// ([`crate::runtime::MemberRespawn::profile`]). The session's next
    /// build declares it (`MemberLaunchMode::Resume::resume_from_role`) and
    /// restamps the session to the member's role. Stored only by the
    /// internal event codec; a reader that predates it ignores it, and
    /// journals written before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) resume_from_role: Option<ProfileName>,
    /// The notice that this row seats its identity on a fresh session because
    /// the archived session the identity was last bound to is gone from the
    /// store (a declared apply's seat of an entry whose history is lost).
    /// Stored only by the internal event codec; a reader that predates it
    /// ignores it, and journals written before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) history_unavailable: Option<crate::runtime::HistoryUnavailable>,
    /// What seated this incarnation when a rotation did: a rotation's
    /// terminal step, which retired the identity's previous incarnation in
    /// the same step, a fresh life of an identity no member held, or a
    /// respawn's seat after the retirement that held its topology
    /// ([`crate::runtime::SeatRotation`]). For the member lifecycle journal
    /// read; the replay reads none of it. Stored only by the internal event
    /// codec; a reader that predates it ignores it, and journals written
    /// before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) seat_rotation: Option<crate::runtime::SeatRotation>,
    /// The session the seat's journal effect named when the row's member ref
    /// carries none: a placed member's, which its member host keeps (the
    /// placed row's ref is the host peer's, with no session). For the member
    /// lifecycle journal read; the replay reads none of it. Stored only by
    /// the internal event codec; a reader that predates it ignores it, and
    /// journals written before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) seat_session: Option<SessionId>,
    /// The decision whose approval branch this row seats: the member's typed
    /// creation source, which only the branch's own opening records
    /// (`MobHandle::open_approval_branch`). Replay records it on the roster
    /// entry, so the branch stays private across a restart. Stored only by
    /// the internal event codec; a reader that predates it ignores it, and
    /// journals written before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) approval_branch: Option<meerkat_core::approval::decision::DecisionId>,
    /// Whether this incarnation's lineage runs under a host's tool dispatch
    /// admission: a fork of a member whose build runs under one (a
    /// `fork_off` child, a member fork, a local temporary-council branch, a
    /// live-delegation fork), or the successor of such a member. The
    /// admission itself is process-local and never persisted: every build of
    /// the member, after a restart too, derives one through the host's spawn
    /// customizer, and a build for which it derives none is refused
    /// (MobMachine's `ResolveMemberDispatchAdmission`). It persists the
    /// record MobMachine makes for this incarnation at its seat
    /// (`member_dispatch_admission_lineage`), and the replay of the row
    /// records it there again. Stored only by the
    /// internal event codec; a reader that predates it ignores it, and
    /// journals written before it decode it as `false`.
    #[serde(skip, default)]
    pub(crate) dispatch_admission_lineage: bool,
    /// Whether this incarnation's kickoff phases are told to its wired peers
    /// ([`crate::KickoffNotices`]): the host's choice at the spawn that
    /// seated it, which a respawn's successor and a rotation's next
    /// incarnation keep. The roster reads it from the row, live and on
    /// replay, and the mob actor reads the roster where it realizes a
    /// kickoff notice. MobMachine holds no copy, and no kickoff phase and no
    /// recovery step reads it. Stored only by the internal event codec, and
    /// only when it is not the default; a reader that predates it ignores it
    /// and sends the notices, and journals written before it decode it as
    /// the default.
    #[serde(skip, default)]
    pub(crate) kickoff_notices: crate::KickoffNotices,
    /// The fork lineage root of a fork-derived member, for operator
    /// instructions: the first member of the fork family this incarnation
    /// belongs to, exactly as its seat recorded it in MobMachine
    /// (`member_instruction_lineage`), or as MobMachine held it for the
    /// identity when a later seat of the same fork (a respawn, a reseat)
    /// wrote its row. A record written for that member and its forks
    /// selects this member. The replay of the row records the root in
    /// MobMachine again, right after the row seated the member. Stored only
    /// by the internal event codec; a reader that predates it ignores it,
    /// and journals written before it decode it as `None`.
    #[serde(skip, default)]
    pub(crate) instruction_lineage_root: Option<AgentIdentity>,
    /// Who seated the member, as the runtime's seat step recorded it: the
    /// seat's kind, the creating member's seat for a kind that has one, and
    /// who recorded and sealed it. A runtime successor's row (a respawn, a
    /// rotation) stores the record of the seat it follows unchanged. It is a
    /// fact of the journal and allows nothing. Stored only by the internal
    /// event codec; a reader that predates it ignores it, and a row written
    /// before it decodes it as `None`, where the member's seat is read from
    /// the row's older members.
    #[serde(skip, default)]
    pub(crate) seat_lineage: Option<crate::runtime::StoredSeatLineage>,
}

impl MemberSpawnedEvent {
    pub fn new(
        agent_identity: AgentIdentity,
        generation: Generation,
        fence_token: FenceToken,
        agent_runtime_id: AgentRuntimeId,
        role: ProfileName,
    ) -> Self {
        Self {
            creation: crate::MemberCreationRecord::default(),
            agent_identity,
            generation,
            fence_token,
            agent_runtime_id,
            role,
            runtime_mode: MobRuntimeMode::AutonomousHost,
            labels: BTreeMap::new(),
            effective_profile_override: None,
            effective_model_override: None,
            continuity_intent: crate::runtime::SpawnContinuityIntent::Ephemeral,
            spawned_by: None,
            fork_job: None,
            fork_source: None,
            fork_overlay: crate::runtime::ForkOverlayOrigin::default(),
            definition_wiring: crate::DefinitionWiring::Applies,
            bridge_member_ref: None,
            identity_intent_authority_digest: None,
            placed_spawn_id: None,
            member_peer_endpoint: None,
            direct_member_fence: None,
            kickoff_prompt: None,
            seat_session_unborn: false,
            seat_build_inputs: None,
            identity_entry: None,
            unknown_identity_entry: None,
            resume_from_role: None,
            history_unavailable: None,
            seat_rotation: None,
            seat_session: None,
            approval_branch: None,
            dispatch_admission_lineage: false,
            kickoff_notices: crate::KickoffNotices::WiredPeers,
            instruction_lineage_root: None,
            seat_lineage: None,
        }
    }

    pub(crate) fn with_approval_branch(
        mut self,
        approval_branch: Option<meerkat_core::approval::decision::DecisionId>,
    ) -> Self {
        self.approval_branch = approval_branch;
        self
    }

    /// The decision whose approval branch this row seats, when it records
    /// one (its member's typed creation source).
    pub(crate) fn approval_branch(&self) -> Option<&meerkat_core::approval::decision::DecisionId> {
        self.approval_branch.as_ref()
    }
    pub(crate) fn with_dispatch_admission_lineage(mut self, lineage: bool) -> Self {
        self.dispatch_admission_lineage = lineage;
        self
    }

    /// Whether this incarnation's lineage runs under a host's tool dispatch
    /// admission.
    pub(crate) fn dispatch_admission_lineage(&self) -> bool {
        self.dispatch_admission_lineage
    }

    pub(crate) fn with_kickoff_notices(mut self, kickoff_notices: crate::KickoffNotices) -> Self {
        self.kickoff_notices = kickoff_notices;
        self
    }

    /// Whether this incarnation's kickoff phases are told to its wired
    /// peers.
    pub(crate) fn kickoff_notices(&self) -> crate::KickoffNotices {
        self.kickoff_notices
    }

    pub(crate) fn with_instruction_lineage_root(mut self, root: Option<AgentIdentity>) -> Self {
        self.instruction_lineage_root = root;
        self
    }

    /// The fork lineage root this row stores for its member, for operator
    /// instructions, when the member is fork-derived.
    pub(crate) fn instruction_lineage_root(&self) -> Option<&AgentIdentity> {
        self.instruction_lineage_root.as_ref()
    }

    pub(crate) fn with_seat_lineage(
        mut self,
        seat_lineage: Option<crate::runtime::StoredSeatLineage>,
    ) -> Self {
        self.seat_lineage = seat_lineage;
        self
    }

    /// The seat record this row stores for its member, when it stores one.
    pub(crate) fn seat_lineage(&self) -> Option<&crate::runtime::StoredSeatLineage> {
        self.seat_lineage.as_ref()
    }

    pub(crate) fn with_history_unavailable(
        mut self,
        history_unavailable: Option<crate::runtime::HistoryUnavailable>,
    ) -> Self {
        self.history_unavailable = history_unavailable;
        self
    }

    pub(crate) fn history_unavailable(&self) -> Option<&crate::runtime::HistoryUnavailable> {
        self.history_unavailable.as_ref()
    }

    pub(crate) fn with_seat_rotation(
        mut self,
        seat_rotation: Option<crate::runtime::SeatRotation>,
    ) -> Self {
        self.seat_rotation = seat_rotation;
        self
    }

    pub(crate) fn seat_rotation(&self) -> Option<&crate::runtime::SeatRotation> {
        self.seat_rotation.as_ref()
    }

    pub(crate) fn with_seat_session(mut self, seat_session: Option<SessionId>) -> Self {
        self.seat_session = seat_session;
        self
    }

    pub(crate) fn seat_session(&self) -> Option<&SessionId> {
        self.seat_session.as_ref()
    }

    pub(crate) fn with_resume_from_role(mut self, resume_from_role: Option<ProfileName>) -> Self {
        self.resume_from_role = resume_from_role;
        self
    }

    pub(crate) fn resume_from_role(&self) -> Option<&ProfileName> {
        self.resume_from_role.as_ref()
    }

    pub(crate) fn with_identity_entry(
        mut self,
        identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
    ) -> Self {
        self.identity_entry = identity_entry;
        self
    }

    pub(crate) fn identity_entry(&self) -> Option<crate::runtime::IdentityEntryOrigin> {
        self.identity_entry
    }

    /// The stored origin token of this row's identity entry when this build
    /// does not know it.
    pub(crate) fn unknown_identity_entry(&self) -> Option<&str> {
        self.unknown_identity_entry.as_deref()
    }

    pub(crate) fn with_seat_session_unborn(mut self, seat_session_unborn: bool) -> Self {
        self.seat_session_unborn = seat_session_unborn;
        self
    }

    pub(crate) fn seat_session_unborn(&self) -> bool {
        self.seat_session_unborn
    }

    pub(crate) fn with_seat_build_inputs(
        mut self,
        seat_build_inputs: Option<crate::runtime::SeatBuildInputs>,
    ) -> Self {
        self.seat_build_inputs = seat_build_inputs;
        self
    }

    pub(crate) fn seat_build_inputs(&self) -> Option<&crate::runtime::SeatBuildInputs> {
        self.seat_build_inputs.as_ref()
    }

    pub(crate) fn with_kickoff_prompt(
        mut self,
        kickoff_prompt: Option<meerkat_core::types::ContentInput>,
    ) -> Self {
        self.kickoff_prompt = kickoff_prompt.map(RecordedKickoffPrompt::Direct);
        self
    }

    pub(crate) fn kickoff_prompt(&self) -> Option<&meerkat_core::types::ContentInput> {
        self.kickoff_prompt
            .as_ref()
            .map(RecordedKickoffPrompt::content)
    }

    pub(crate) fn with_initial_turn_prompt(
        mut self,
        prompt: meerkat_core::types::ContentInput,
    ) -> Self {
        self.kickoff_prompt = Some(RecordedKickoffPrompt::InitialTurn(prompt));
        self
    }

    pub(crate) fn with_bridge_member_ref(mut self, bridge_member_ref: Option<MemberRef>) -> Self {
        self.bridge_member_ref = bridge_member_ref;
        self
    }

    pub(crate) fn with_member_peer_endpoint(
        mut self,
        member_peer_endpoint: Option<TrustedPeerDescriptor>,
    ) -> Self {
        self.member_peer_endpoint = member_peer_endpoint;
        self
    }

    pub(crate) fn bridge_member_ref(&self) -> Option<&MemberRef> {
        self.bridge_member_ref.as_ref()
    }

    pub(crate) fn with_identity_intent_authority_digest(
        mut self,
        authority_digest: Option<String>,
    ) -> Self {
        self.identity_intent_authority_digest = authority_digest;
        self
    }

    pub(crate) fn identity_intent_authority_digest(&self) -> Option<&str> {
        self.identity_intent_authority_digest.as_deref()
    }

    pub(crate) fn with_placed_spawn_id(
        mut self,
        placed_spawn_id: Option<crate::ids::PlacedSpawnId>,
    ) -> Self {
        self.placed_spawn_id = placed_spawn_id;
        self
    }

    pub(crate) fn placed_spawn_id(&self) -> Option<&crate::ids::PlacedSpawnId> {
        self.placed_spawn_id.as_ref()
    }

    pub(crate) fn member_peer_endpoint(&self) -> Option<&TrustedPeerDescriptor> {
        self.member_peer_endpoint.as_ref()
    }

    pub(crate) fn with_direct_member_fence(
        mut self,
        direct_member_fence: Option<BridgeDirectMemberFence>,
    ) -> Self {
        self.direct_member_fence = direct_member_fence;
        self
    }

    pub(crate) fn direct_member_fence(&self) -> Option<&BridgeDirectMemberFence> {
        self.direct_member_fence.as_ref()
    }
}

/// What a [`MobJournalRecordKind::MemberOperationOwnerRecorded`] record
/// says of a member's operation owner. Non-exhaustive: a later release can
/// record another fact without another record kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemberOperationOwnerRecord {
    /// The registration of the session the member reports its dispatched
    /// work to ended, or a load could not confirm that session as live: the
    /// member is refused until its host releases it.
    OwnerEnded,
    /// The host released the member from its operation owner: the member
    /// owns its own work from its next wake on, whenever its former owner
    /// ends.
    Released,
    /// The end an earlier `owner_ended` row recorded was not applied (the
    /// verb that would have ended the owner answered an error).
    OwnerEndNotApplied,
}

/// Public payload of a record of a member's operation owner
/// ([`MobJournalRecordKind::MemberOperationOwnerRecorded`]).
///
/// The session the member sat on when the fact was recorded is kept as
/// crate-internal replay metadata only; it is stored with the record and is
/// intentionally not part of the public payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberOperationOwnerJournalRecord {
    /// The member the record is about.
    pub agent_identity: AgentIdentity,
    /// What is recorded. For a stored record whose word this build does not
    /// know (a later release's), this reads
    /// [`MemberOperationOwnerRecord::OwnerEnded`]: the load holds the member
    /// the record is about, as it does for a recorded end, and refuses the
    /// journal as unreadable where it cannot hold it (the member holds a
    /// recorded release). That hold is lifted by a later
    /// [`MemberOperationOwnerRecord::Released`] about the member and by no
    /// other word this build knows: a later
    /// [`MemberOperationOwnerRecord::OwnerEndNotApplied`] leaves the member
    /// held.
    ///
    /// A public reader cannot tell the two apart: this field reads
    /// `OwnerEnded` for a word this build does not know as it does for a
    /// recorded end, and the payload's own serialization writes
    /// `owner_ended`. The store's codec keeps the stored word.
    pub record: MemberOperationOwnerRecord,
    /// The session the member sat on when the fact was recorded. Stored
    /// only by the internal journal codec.
    #[serde(skip, default)]
    pub(crate) session_id: Option<SessionId>,
    /// The stored word, when this build does not know it: kept as it was
    /// stored and written back as it was stored, also by a store that
    /// writes again a record it read (a host store's checkpoint does). The
    /// word is all that is kept: a member of the stored payload that this
    /// build does not know is not read, and a store that writes the record
    /// again writes it without that member.
    #[serde(skip, default)]
    pub(crate) unknown_word: Option<String>,
}

impl MemberOperationOwnerJournalRecord {
    pub(crate) fn new(
        agent_identity: AgentIdentity,
        record: MemberOperationOwnerRecord,
        session_id: SessionId,
    ) -> Self {
        Self {
            agent_identity,
            record,
            session_id: Some(session_id),
            unknown_word: None,
        }
    }

    /// The session the member sat on when the fact was recorded; `None` for
    /// a row whose stored form holds none.
    pub(crate) fn session_id(&self) -> Option<&SessionId> {
        self.session_id.as_ref()
    }

    /// The stored word of a record whose word this build does not know;
    /// `None` for a record of a word it knows.
    pub(crate) fn unknown_word(&self) -> Option<&str> {
        self.unknown_word.as_deref()
    }
}

/// The stored key of [`MemberOperationOwnerJournalRecord::session_id`].
const MEMBER_OPERATION_OWNER_SESSION_KEY: &str = "operation_owner_member_session_id";

/// Public identity-native payload for a recovered session binding.
///
/// The bridge session id and its exact recovered comms endpoint are kept as
/// crate-internal replay metadata only; they are intentionally not serialized
/// on the public event surface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemberSessionBindingRecoveredEvent {
    /// Stable member identity whose bridge binding was recovered.
    pub agent_identity: AgentIdentity,
    /// Runtime incarnation the recovered binding belongs to.
    pub agent_runtime_id: AgentRuntimeId,
    /// Recovered bridge session id for the member.
    /// Not part of the public identity-native contract.
    #[serde(skip, default)]
    pub(crate) bridge_session_id: Option<SessionId>,
    /// Exact comms endpoint bound to the recovered bridge session.
    ///
    /// A snapshotless session-head repair can preserve the member generation
    /// while moving it to a different session runtime. Persisting the endpoint
    /// with that recovery event keeps retirement cleanup exact after another
    /// cold restart.
    #[serde(skip, default)]
    pub(crate) member_peer_endpoint: Option<TrustedPeerDescriptor>,
    /// Whether this row records the first creation of a seated member's
    /// session (its first wake created it under the seat's session id): the
    /// durable clear of MobMachine's unborn-seat fact, so a session lost
    /// later is never recreated empty. The binding itself is unchanged.
    /// Stored only by the internal event codec; journals written before it
    /// decode it as `false`.
    #[serde(skip, default)]
    pub(crate) seat_session_born: bool,
    /// Whether this row records the adoption of a legacy member as an
    /// identity entry, with the entry's origin: the binding (the member's
    /// unchanged session) is recovered as current, and replay records the
    /// entry (`RecoverIdentityEntry`). Stored only by the internal event
    /// codec; a reader that predates it ignores it and replays the row as the
    /// recovery of a current binding, which changes nothing. Journals written
    /// before it decode it as absent.
    #[serde(skip, default)]
    pub(crate) identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
    /// The stored origin token of this row's identity entry when this build
    /// does not know it (a row a later release wrote): the replay reserves
    /// the identity's name as unreadable, and the internal codec writes the
    /// token back as it was stored.
    #[serde(skip, default)]
    pub(crate) unknown_identity_entry: Option<String>,
}

impl MemberSessionBindingRecoveredEvent {
    pub(crate) fn new(
        agent_identity: AgentIdentity,
        agent_runtime_id: AgentRuntimeId,
        bridge_session_id: SessionId,
    ) -> Self {
        Self {
            agent_identity,
            agent_runtime_id,
            bridge_session_id: Some(bridge_session_id),
            member_peer_endpoint: None,
            seat_session_born: false,
            identity_entry: None,
            unknown_identity_entry: None,
        }
    }

    /// The row the adoption of a legacy member as an identity entry writes:
    /// the member's current binding, unchanged, with its durable endpoint
    /// when there is one, and the entry's origin.
    pub(crate) fn identity_entry_adopted(
        agent_identity: AgentIdentity,
        agent_runtime_id: AgentRuntimeId,
        bridge_session_id: SessionId,
        member_peer_endpoint: Option<TrustedPeerDescriptor>,
        origin: crate::runtime::IdentityEntryOrigin,
    ) -> Self {
        Self {
            member_peer_endpoint,
            identity_entry: Some(origin),
            ..Self::new(agent_identity, agent_runtime_id, bridge_session_id)
        }
    }

    pub(crate) fn identity_entry(&self) -> Option<crate::runtime::IdentityEntryOrigin> {
        self.identity_entry
    }

    /// The stored origin token of this row's identity entry when this build
    /// does not know it.
    pub(crate) fn unknown_identity_entry(&self) -> Option<&str> {
        self.unknown_identity_entry.as_deref()
    }

    /// The row a seated member's first wake writes once it created the
    /// member's session under the seat's session id.
    pub(crate) fn seat_session_born(
        agent_identity: AgentIdentity,
        agent_runtime_id: AgentRuntimeId,
        bridge_session_id: SessionId,
    ) -> Self {
        Self {
            seat_session_born: true,
            ..Self::new(agent_identity, agent_runtime_id, bridge_session_id)
        }
    }

    pub(crate) fn records_seat_session_born(&self) -> bool {
        self.seat_session_born
    }

    pub(crate) fn with_member_peer_endpoint(
        mut self,
        member_peer_endpoint: Option<TrustedPeerDescriptor>,
    ) -> Self {
        self.member_peer_endpoint = member_peer_endpoint;
        self
    }

    pub(crate) fn bridge_session_id(&self) -> Option<&SessionId> {
        self.bridge_session_id.as_ref()
    }

    pub(crate) fn member_peer_endpoint(&self) -> Option<&TrustedPeerDescriptor> {
        self.member_peer_endpoint.as_ref()
    }
}

/// What a [`MobEventKind::MemberRetired`] row records for the member
/// lifecycle journal read ([`crate::MemberLifecycleEvent::Retired`]) beyond
/// its public fields: the session the retired incarnation was bound to, the
/// identity entry it was the member of, why it ended, and the rotation whose
/// terminal step retired it.
///
/// MobMachine decided each in the step that ended the incarnation: the
/// writer records them from the machine's state before that step and from
/// the step's journal effect. The replay reads none of them; a host reads
/// them through the journal read ([`crate::MobHandle::member_lifecycle_events`]).
/// The internal event codec stores them (`retired_session`, `retired_cause`,
/// `retired_entry`, `retired_rotation`) and the public event payload never
/// carries them; a row written before them decodes them as absent (the
/// default), and a fact in a form this build cannot read decodes as absent
/// on its own. Two rows that close a spawn record none: the row after a
/// membership step that failed once the spawn row was durable, and the end
/// of a resumed spawn's rollback, which MobMachine records without a
/// journal effect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberRetiredFacts {
    /// The session its `MemberRetired` journal effect names: the session the
    /// incarnation was bound to at its end (none for a peer-only member).
    pub(crate) session_id: Option<SessionId>,
    /// Why the incarnation ended, when the journal records it: the declared
    /// apply's seal unlisted the identity, and the end ended its entry.
    pub(crate) cause: Option<crate::runtime::MemberRetirementCause>,
    /// The identity entry the incarnation was the member of when its
    /// retirement ended (read before the step that may end the entry).
    pub(crate) identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
    /// The stored origin token of the row's identity entry when this build
    /// does not know it (a row a later release wrote): the internal codec
    /// writes it back as it was stored.
    pub(crate) unknown_identity_entry: Option<String>,
    /// The rotation whose terminal step retired the incarnation and seated
    /// the identity's next one.
    pub(crate) rotation: Option<crate::runtime::RetiredRotation>,
    /// Whether the end of the retirement ended the identity itself (a plain
    /// retire of a worker, or the end of an unlisted or removed entry's
    /// retirement), as the terminal step read it: the replay moves the
    /// identity's life marker again for such a row. Stored only when true.
    pub(crate) identity_ended: bool,
    /// The background shell jobs of the retired incarnation's session that
    /// had not ended when its retirement recorded this row, each by its job
    /// id: jobs that were asked to end at the session's archive and whose
    /// end was not yet recorded, and jobs that archive did not reach. A job
    /// named here may have ended since; its own read says. `Some` when the
    /// retirement's read of the archived session answered: an empty list is
    /// that read's word that none was left. `None` when nothing is known:
    /// the retirement archived no session, the session service could not
    /// say or refused the read, or the row was written before this fact.
    /// Stored whenever it is `Some`, an empty list included.
    pub(crate) jobs_not_ended: Option<Vec<String>>,
}

impl MemberRetiredFacts {
    pub(crate) fn new(
        session_id: Option<SessionId>,
        cause: Option<crate::runtime::MemberRetirementCause>,
        identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
        rotation: Option<crate::runtime::RetiredRotation>,
    ) -> Self {
        Self {
            session_id,
            cause,
            identity_entry,
            unknown_identity_entry: None,
            rotation,
            identity_ended: false,
            jobs_not_ended: None,
        }
    }

    /// These facts, recording whether the retirement's end ended the
    /// identity.
    #[must_use]
    pub(crate) fn with_identity_ended(mut self, identity_ended: bool) -> Self {
        self.identity_ended = identity_ended;
        self
    }

    /// These facts, recording what the retirement's read of the archived
    /// session answered about its background shell jobs that had not ended:
    /// `Some` with the read's list (empty when none was left), `None` when
    /// no read answered.
    #[must_use]
    pub(crate) fn with_jobs_not_ended(mut self, jobs_not_ended: Option<Vec<String>>) -> Self {
        self.jobs_not_ended = jobs_not_ended;
        self
    }
}

#[cfg(any(test, feature = "test-support"))]
impl MemberRetiredFacts {
    /// Test support: the facts a `MemberRetired` row records, for a test
    /// that injects the row into a mob store ([`NewMobEvent::for_test`])
    /// and reads it back through the member lifecycle journal read: the
    /// session the retired incarnation was bound to at its end, why it
    /// ended, the identity entry it was the member of and the rotation that
    /// retired it.
    #[must_use]
    pub fn for_test(
        session_id: Option<SessionId>,
        cause: Option<crate::runtime::MemberRetirementCause>,
        identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
        rotation: Option<crate::runtime::RetiredRotation>,
    ) -> Self {
        Self::new(session_id, cause, identity_entry, rotation)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl MemberRetiredFacts {
    /// Write the facts into a stored `MemberRetired` row's kind object, each
    /// under its own key; an absent fact writes no key.
    fn encode_stored(
        &self,
        kind: &mut serde_json::Map<String, Value>,
    ) -> Result<(), serde_json::Error> {
        if let Some(session_id) = &self.session_id {
            kind.insert(
                "retired_session".to_string(),
                serde_json::to_value(session_id)?,
            );
        }
        if let Some(cause) = self.cause {
            kind.insert(
                "retired_cause".to_string(),
                Value::String(cause.as_stored().to_string()),
            );
        }
        // The entry's origin, or the token of an origin this build does not
        // know, written back as it was stored.
        if let Some(token) = self
            .identity_entry
            .map(|origin| origin.as_stored().to_string())
            .or_else(|| self.unknown_identity_entry.clone())
        {
            kind.insert("retired_entry".to_string(), Value::String(token));
        }
        if let Some(rotation) = &self.rotation {
            kind.insert("retired_rotation".to_string(), rotation.to_stored()?);
        }
        if self.identity_ended {
            kind.insert("retired_identity_ended".to_string(), Value::Bool(true));
        }
        // Written whenever the read answered, an empty list included: the
        // key's presence is "the read was made", its absence "not known".
        if let Some(jobs_not_ended) = &self.jobs_not_ended {
            kind.insert(
                "retired_jobs_not_ended".to_string(),
                Value::Array(jobs_not_ended.iter().cloned().map(Value::String).collect()),
            );
        }
        Ok(())
    }

    /// Take the facts out of a stored `MemberRetired` row's kind object. A
    /// row written before them reads them absent. Each fact this build
    /// cannot read (a later release's value, or a shape it does not know)
    /// reads as absent on its own, and the row decodes: the facts are
    /// journal-only, and the replay reads none of them. An entry origin
    /// token this build does not know keeps its token for the next encode.
    fn take_stored(kind: &mut serde_json::Map<String, Value>) -> Self {
        let session_id = kind
            .remove("retired_session")
            .and_then(|session| serde_json::from_value::<SessionId>(session).ok());
        let cause = kind
            .remove("retired_cause")
            .as_ref()
            .and_then(Value::as_str)
            .and_then(crate::runtime::MemberRetirementCause::from_stored);
        let entry = kind
            .remove("retired_entry")
            .and_then(|entry| entry.as_str().map(str::to_string));
        let identity_entry = entry
            .as_deref()
            .and_then(crate::runtime::IdentityEntryOrigin::from_stored);
        let unknown_identity_entry = entry.filter(|_| identity_entry.is_none());
        let rotation = kind
            .remove("retired_rotation")
            .and_then(|rotation| crate::runtime::RetiredRotation::from_stored(&rotation));
        let identity_ended = kind
            .remove("retired_identity_ended")
            .and_then(|ended| ended.as_bool())
            .unwrap_or(false);
        // A list this build cannot read whole (not an array, or an element
        // that is not a string) reads as absent, which is "not known": a
        // part of it would name some jobs as if they were all, and an empty
        // list would say none was left.
        let jobs_not_ended = kind
            .remove("retired_jobs_not_ended")
            .and_then(|jobs| serde_json::from_value::<Vec<String>>(jobs).ok());
        Self {
            session_id,
            cause,
            identity_entry,
            unknown_identity_entry,
            rotation,
            identity_ended,
            jobs_not_ended,
        }
    }
}

pub(crate) fn is_ephemeral_continuity(intent: &crate::runtime::SpawnContinuityIntent) -> bool {
    matches!(intent, crate::runtime::SpawnContinuityIntent::Ephemeral)
}

/// What one journal row records of MobMachine's unborn-seat fact
/// (`member_seat_session_unborn` and `unborn_seat_sessions`): the row of a
/// seat or a rotation that built nothing marks the member's session unborn,
/// and the row its first wake writes once it created the session marks it
/// born. Replay restores the machine's fact from these rows
/// (`RecoverMemberSeatSession`), and the member binding history folds the
/// same rows the same way, so the offline read and the machine answer one
/// fact.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SeatSessionRow<'a> {
    pub(crate) agent_identity: &'a AgentIdentity,
    pub(crate) agent_runtime_id: &'a AgentRuntimeId,
    /// The session the row names.
    pub(crate) session_id: Option<&'a SessionId>,
    /// `true` for the seat's row, `false` for the born row.
    pub(crate) unborn: bool,
}

impl MobEventKind {
    /// The unborn-seat fact this row records, when it records one (see
    /// `SeatSessionRow`).
    pub(crate) fn seat_session_row(&self) -> Option<SeatSessionRow<'_>> {
        match self {
            Self::MemberSpawned(spawned) if spawned.seat_session_unborn() => Some(SeatSessionRow {
                agent_identity: &spawned.agent_identity,
                agent_runtime_id: &spawned.agent_runtime_id,
                session_id: spawned
                    .bridge_member_ref()
                    .and_then(MemberRef::bridge_session_id),
                unborn: true,
            }),
            Self::MemberSessionBindingRecovered(recovered)
                if recovered.records_seat_session_born() =>
            {
                Some(SeatSessionRow {
                    agent_identity: &recovered.agent_identity,
                    agent_runtime_id: &recovered.agent_runtime_id,
                    session_id: recovered.bridge_session_id(),
                    unborn: false,
                })
            }
            _ => None,
        }
    }

    /// The rotation a retirement start row records, if any.
    pub(crate) fn retirement_rotation(&self) -> Option<&crate::runtime::MemberRotationRecord> {
        match self {
            Self::MemberRetirementStarted { rotation, .. } => rotation.as_deref(),
            _ => None,
        }
    }

    /// The cause a retirement start row records, if any.
    pub(crate) fn retirement_cause(&self) -> Option<crate::runtime::MemberRetirementCause> {
        match self {
            Self::MemberRetirementStarted { cause, .. } => *cause,
            _ => None,
        }
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
impl MobEventKind {
    pub(crate) fn member_spawned(&self) -> Option<&MemberSpawnedEvent> {
        match self {
            Self::MemberSpawned(event) => Some(event),
            _ => None,
        }
    }

    pub(crate) fn member_spawned_mut(&mut self) -> Option<&mut MemberSpawnedEvent> {
        match self {
            Self::MemberSpawned(event) => Some(event),
            _ => None,
        }
    }

    pub(crate) fn member_session_binding_recovered(
        &self,
    ) -> Option<&MemberSessionBindingRecoveredEvent> {
        match self {
            Self::MemberSessionBindingRecovered(event) => Some(event),
            _ => None,
        }
    }

    pub(crate) fn member_session_binding_recovered_mut(
        &mut self,
    ) -> Option<&mut MemberSessionBindingRecoveredEvent> {
        match self {
            Self::MemberSessionBindingRecovered(event) => Some(event),
            _ => None,
        }
    }

    pub(crate) fn respawn_topology_abandoned_correlation(
        &self,
    ) -> Option<(
        &AgentIdentity,
        Generation,
        Option<&AgentRuntimeId>,
        Option<FenceToken>,
    )> {
        match self {
            Self::RespawnTopologyAbandoned {
                agent_identity,
                generation,
                agent_runtime_id,
                fence_token,
            } => Some((
                agent_identity,
                *generation,
                agent_runtime_id.as_ref(),
                *fence_token,
            )),
            _ => None,
        }
    }

    pub(crate) fn set_respawn_topology_abandoned_correlation(
        &mut self,
        exact_runtime_id: AgentRuntimeId,
        exact_fence_token: FenceToken,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::RespawnTopologyAbandoned {
                agent_identity,
                generation,
                agent_runtime_id,
                fence_token,
            } => {
                if exact_runtime_id.identity != *agent_identity
                    || exact_runtime_id.generation != *generation
                {
                    return Err(stored_mob_event_format_error(
                        "stored RespawnTopologyAbandoned agent_runtime_id must match agent_identity and generation",
                    ));
                }
                *agent_runtime_id = Some(exact_runtime_id);
                *fence_token = Some(exact_fence_token);
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored respawn topology correlation belongs only to RespawnTopologyAbandoned",
            )),
        }
    }

    pub(crate) fn retiring_peer_endpoint(&self) -> Option<&TrustedPeerDescriptor> {
        match self {
            Self::MemberRetirementStarted {
                retiring_peer_endpoint,
                ..
            } => retiring_peer_endpoint.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn set_retiring_peer_endpoint(
        &mut self,
        endpoint: TrustedPeerDescriptor,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::MemberRetirementStarted {
                retiring_peer_endpoint,
                ..
            } => {
                *retiring_peer_endpoint = Some(endpoint);
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored retiring_peer_endpoint belongs only to MemberRetirementStarted",
            )),
        }
    }

    pub(crate) fn preserves_machine_topology(&self) -> bool {
        matches!(
            self,
            Self::MemberRetirementStarted {
                preserve_machine_topology: true,
                ..
            }
        )
    }

    pub(crate) fn set_preserve_machine_topology(
        &mut self,
        preserve_machine_topology: bool,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::MemberRetirementStarted {
                preserve_machine_topology: stored,
                ..
            } => {
                *stored = preserve_machine_topology;
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored preserve_machine_topology belongs only to MemberRetirementStarted",
            )),
        }
    }

    pub(crate) fn set_retirement_rotation(
        &mut self,
        record: crate::runtime::MemberRotationRecord,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::MemberRetirementStarted { rotation, .. } => {
                *rotation = Some(Box::new(record));
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored rotation belongs only to MemberRetirementStarted",
            )),
        }
    }

    pub(crate) fn set_retirement_cause(
        &mut self,
        retirement_cause: crate::runtime::MemberRetirementCause,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::MemberRetirementStarted { cause, .. } => {
                *cause = Some(retirement_cause);
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored cause belongs only to MemberRetirementStarted",
            )),
        }
    }

    /// Whether a `MemberRetired` row records that its retirement archived
    /// the member's session.
    pub(crate) fn retired_session_archived(&self) -> bool {
        matches!(
            self,
            Self::MemberRetired {
                session_archived: true,
                ..
            }
        )
    }

    pub(crate) fn set_retired_session_archived(
        &mut self,
        archived: bool,
    ) -> Result<(), serde_json::Error> {
        match self {
            Self::MemberRetired {
                session_archived, ..
            } => {
                *session_archived = archived;
                Ok(())
            }
            _ => Err(stored_mob_event_format_error(
                "stored session_archived belongs only to MemberRetired",
            )),
        }
    }

    /// The facts a `MemberRetired` row records for the member lifecycle
    /// journal read.
    pub(crate) fn retired_facts(&self) -> Option<&MemberRetiredFacts> {
        match self {
            Self::MemberRetired { facts, .. } => Some(facts),
            _ => None,
        }
    }

    pub(crate) fn retired_facts_mut(&mut self) -> Option<&mut MemberRetiredFacts> {
        match self {
            Self::MemberRetired { facts, .. } => Some(facts),
            _ => None,
        }
    }
}

/// Encode a stored mob event, preserving internal replay-only fields that are
/// intentionally omitted from the public event contract.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn encode_stored_mob_event(event: &MobEvent) -> Result<Vec<u8>, serde_json::Error> {
    let mut value = serde_json::to_value(event)?;
    if let Some(body) = event.kind.operator_instruction_body()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("body".to_string(), Value::String(body.to_string()));
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(bridge_member_ref) = member_spawned.bridge_member_ref()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "bridge_member_ref".to_string(),
            serde_json::to_value(bridge_member_ref)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(authority_digest) = member_spawned.identity_intent_authority_digest()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "identity_intent_authority_digest".to_string(),
            serde_json::to_value(authority_digest)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(placed_spawn_id) = member_spawned.placed_spawn_id()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "placed_spawn_id".to_string(),
            serde_json::to_value(placed_spawn_id)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(member_peer_endpoint) = member_spawned.member_peer_endpoint()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "member_peer_endpoint".to_string(),
            serde_json::to_value(member_peer_endpoint)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(direct_member_fence) = member_spawned.direct_member_fence()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "direct_member_fence".to_string(),
            serde_json::to_value(direct_member_fence)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(kickoff_prompt) = member_spawned.kickoff_prompt()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "kickoff_prompt".to_string(),
            serde_json::to_value(kickoff_prompt)?,
        );
        if matches!(
            member_spawned.kickoff_prompt,
            Some(RecordedKickoffPrompt::InitialTurn(_))
        ) {
            if member_spawned.runtime_mode != MobRuntimeMode::TurnDriven {
                return Err(stored_mob_event_format_error(
                    "an initial-turn kickoff requires a turn-driven member",
                ));
            }
            kind.insert("kickoff_as_initial_turn".to_string(), Value::Bool(true));
        }
    }
    if let Some(recovered) = event.kind.member_session_binding_recovered()
        && let Some(bridge_session_id) = recovered.bridge_session_id()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "bridge_session_id".to_string(),
            serde_json::to_value(bridge_session_id)?,
        );
    }
    if let Some(recovered) = event.kind.member_session_binding_recovered()
        && let Some(member_peer_endpoint) = recovered.member_peer_endpoint()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "member_peer_endpoint".to_string(),
            serde_json::to_value(member_peer_endpoint)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && member_spawned.seat_session_unborn()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("seat_session_unborn".to_string(), Value::Bool(true));
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && member_spawned.dispatch_admission_lineage()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("dispatch_admission_lineage".to_string(), Value::Bool(true));
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && !member_spawned.kickoff_notices().tells_wired_peers()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "kickoff_notices".to_string(),
            serde_json::to_value(member_spawned.kickoff_notices())?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(root) = member_spawned.instruction_lineage_root()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "instruction_lineage_root".to_string(),
            serde_json::to_value(root)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(seat_lineage) = member_spawned.seat_lineage()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "seat_lineage".to_string(),
            serde_json::to_value(seat_lineage)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(seat_build_inputs) = member_spawned.seat_build_inputs()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "seat_build_inputs".to_string(),
            serde_json::to_value(seat_build_inputs)?,
        );
    }
    if let Some(recovered) = event.kind.member_session_binding_recovered()
        && recovered.records_seat_session_born()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("seat_session_born".to_string(), Value::Bool(true));
    }
    // The entry's origin, or the token of an origin this build does not
    // know, written back as it was stored.
    let identity_entry = event
        .kind
        .member_spawned()
        .and_then(|spawned| {
            spawned
                .identity_entry()
                .map(|origin| origin.as_stored().to_string())
                .or_else(|| spawned.unknown_identity_entry().map(str::to_string))
        })
        .or_else(|| {
            event
                .kind
                .member_session_binding_recovered()
                .and_then(|recovered| {
                    recovered
                        .identity_entry()
                        .map(|origin| origin.as_stored().to_string())
                        .or_else(|| recovered.unknown_identity_entry().map(str::to_string))
                })
        });
    if let Some(identity_entry) = identity_entry
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("identity_entry".to_string(), Value::String(identity_entry));
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(resume_from_role) = member_spawned.resume_from_role()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "resume_from_role".to_string(),
            serde_json::to_value(resume_from_role)?,
        );
    }
    if let Some((agent_identity, generation, agent_runtime_id, fence_token)) =
        event.kind.respawn_topology_abandoned_correlation()
    {
        let agent_runtime_id = agent_runtime_id.ok_or_else(|| {
            stored_mob_event_format_error(
                "stored RespawnTopologyAbandoned missing exact agent_runtime_id",
            )
        })?;
        let fence_token = fence_token.ok_or_else(|| {
            stored_mob_event_format_error(
                "stored RespawnTopologyAbandoned missing exact fence_token",
            )
        })?;
        if agent_runtime_id.identity != *agent_identity || agent_runtime_id.generation != generation
        {
            return Err(stored_mob_event_format_error(
                "stored RespawnTopologyAbandoned agent_runtime_id must match agent_identity and generation",
            ));
        }
        let kind = value
            .get_mut("kind")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| {
                stored_mob_event_format_error(
                    "stored RespawnTopologyAbandoned kind must be an object",
                )
            })?;
        kind.insert(
            "agent_runtime_id".to_string(),
            serde_json::to_value(agent_runtime_id)?,
        );
        kind.insert(
            "fence_token".to_string(),
            serde_json::to_value(fence_token)?,
        );
    }
    if let Some(retiring_peer_endpoint) = event.kind.retiring_peer_endpoint()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "retiring_peer_endpoint".to_string(),
            serde_json::to_value(retiring_peer_endpoint)?,
        );
    }
    if event.kind.preserves_machine_topology()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "preserve_machine_topology".to_string(),
            serde_json::to_value(true)?,
        );
    }
    if let Some(rotation) = event.kind.retirement_rotation()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("rotation".to_string(), serde_json::to_value(rotation)?);
    }
    if let Some(cause) = event.kind.retirement_cause()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "cause".to_string(),
            Value::String(cause.as_stored().to_string()),
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(history_unavailable) = member_spawned.history_unavailable()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "history_unavailable".to_string(),
            serde_json::to_value(history_unavailable)?,
        );
    }
    if event.kind.retired_session_archived()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("session_archived".to_string(), Value::Bool(true));
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(seat_rotation) = member_spawned.seat_rotation()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert("seat_rotation".to_string(), seat_rotation.to_stored()?);
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(seat_session) = member_spawned.seat_session()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "seat_session".to_string(),
            serde_json::to_value(seat_session)?,
        );
    }
    if let Some(member_spawned) = event.kind.member_spawned()
        && let Some(decision) = member_spawned.approval_branch()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        kind.insert(
            "approval_branch".to_string(),
            Value::String(decision.as_str().to_owned()),
        );
    }
    if let Some(facts) = event.kind.retired_facts()
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        facts.encode_stored(kind)?;
    }
    serde_json::to_vec(&serde_json::json!({
        "schema_version": stored_mob_event_schema_version(&event.kind),
        "event": value,
    }))
}

/// The stored schema version of one event kind: the operator-instruction
/// journal events are stored at
/// [`meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION`], so a
/// release before operator instructions refuses a journal that holds one,
/// and membership rows carrying first-turn admission or a model reset also
/// require their own reader. Other rows retain their original format.
#[cfg(not(target_arch = "wasm32"))]
fn stored_mob_event_schema_version(kind: &MobEventKind) -> u32 {
    let inputs = kind
        .member_spawned()
        .and_then(MemberSpawnedEvent::seat_build_inputs)
        .or_else(|| {
            kind.retirement_rotation()?
                .successor
                .seat_build_inputs
                .as_ref()
        });
    if inputs.is_some_and(|inputs| inputs.model_reset.is_some()) {
        SELECTED_MODEL_RESET_VERSION
    } else if kind.member_spawned().is_some_and(|member| {
        matches!(
            member.kickoff_prompt,
            Some(RecordedKickoffPrompt::InitialTurn(_))
        )
    }) {
        INITIAL_TURN_MEMBERSHIP_VERSION
    } else if kind.journals_operator_instructions() {
        meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION
    } else {
        CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION
    }
}

/// The stored schema version a stored row's kind type tag requires (see
/// [`stored_mob_event_schema_version`]).
#[cfg(not(target_arch = "wasm32"))]
fn stored_mob_event_schema_version_for_type(kind_type: Option<&str>) -> u32 {
    match kind_type {
        Some(kind_type)
            if crate::operator_instruction::OPERATOR_INSTRUCTION_EVENT_TYPES
                .contains(&kind_type) =>
        {
            meerkat_core::OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION
        }
        _ => CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION,
    }
}

/// One stored row of a mob's journal: an event, or a host's record.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub(crate) enum StoredJournalRow {
    /// An event of the mob.
    Event(MobEvent),
    /// A record a host wrote about the mob ([`MobJournalRecord`]).
    Record(MobJournalRecord),
}

/// Encode a host's record as a journal row: the envelope and the stored
/// schema version of an event row, with the record's kind as its kind.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn encode_stored_mob_journal_record(
    record: &MobJournalRecord,
) -> Result<Vec<u8>, serde_json::Error> {
    let mut value = serde_json::to_value(record)?;
    // The session a record of a member's operation owner names is stored
    // with the record's kind, under its own key. A word this build does not
    // know is written back as it was stored.
    if let MobJournalRecordKind::MemberOperationOwnerRecorded(recorded) = &record.kind
        && let Some(kind) = value.get_mut("kind").and_then(Value::as_object_mut)
    {
        if let Some(session_id) = recorded.session_id() {
            kind.insert(
                MEMBER_OPERATION_OWNER_SESSION_KEY.to_string(),
                serde_json::to_value(session_id)?,
            );
        }
        if let Some(word) = recorded.unknown_word() {
            kind.insert("record".to_string(), Value::String(word.to_string()));
        }
    }
    serde_json::to_vec(&serde_json::json!({
        "schema_version": CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION,
        "event": value,
    }))
}

/// Decode the payload of a stored journal row whose kind is a host record's,
/// restoring the crate-internal fields stored with it.
#[cfg(not(target_arch = "wasm32"))]
fn decode_stored_mob_journal_record(
    mut value: JournalPayload,
) -> Result<MobJournalRecord, serde_json::Error> {
    let operation_owner_member_session = value
        .kind_mut()
        .and_then(Value::as_object_mut)
        .and_then(|kind| {
            if kind.get("type").and_then(Value::as_str) == Some(MEMBER_OPERATION_OWNER_RECORD_TYPE)
            {
                kind.remove(MEMBER_OPERATION_OWNER_SESSION_KEY)
            } else {
                None
            }
        })
        .map(serde_json::from_value::<Option<SessionId>>)
        .transpose()?
        .flatten();
    // A record of a member's operation owner whose word this build does not
    // know (a later release's) still names the member it is about. It
    // decodes as a record of an ended owner, with the word kept as stored:
    // the load holds that member, or refuses the journal where it cannot.
    // A record whose member or word does not parse is refused here, as
    // before.
    let unknown_operation_owner_word = value
        .kind_mut()
        .and_then(Value::as_object_mut)
        .filter(|kind| {
            kind.get("type").and_then(Value::as_str) == Some(MEMBER_OPERATION_OWNER_RECORD_TYPE)
        })
        .and_then(|kind| {
            let word = kind.get("record").and_then(Value::as_str)?;
            if serde_json::from_value::<MemberOperationOwnerRecord>(Value::String(word.to_string()))
                .is_ok()
            {
                return None;
            }
            let word = word.to_string();
            kind.insert(
                "record".to_string(),
                serde_json::to_value(MemberOperationOwnerRecord::OwnerEnded).ok()?,
            );
            Some(word)
        });
    let mut record: MobJournalRecord = match value {
        JournalPayload::Parsed {
            cursor,
            timestamp,
            mob_id,
            kind,
        } => MobJournalRecord {
            cursor,
            timestamp,
            mob_id,
            kind: serde_json::from_value(kind)?,
        },
        JournalPayload::Json(value) => serde_json::from_value(value)?,
    };
    if let MobJournalRecordKind::MemberOperationOwnerRecorded(recorded) = &mut record.kind {
        recorded.session_id = operation_owner_member_session;
        recorded.unknown_word = unknown_operation_owner_word;
    }
    Ok(record)
}

/// Decode a stored journal row that must be an event. Test builds only:
/// every product read decodes the row ([`decode_stored_journal_row`]) and
/// says what it does with a record.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn decode_stored_mob_event(bytes: &[u8]) -> Result<MobEvent, serde_json::Error> {
    match decode_stored_journal_row(bytes)? {
        StoredJournalRow::Event(event) => Ok(event),
        StoredJournalRow::Record(record) => Err(stored_mob_event_format_error(format!(
            "stored journal row at cursor {} is a record, not an event",
            record.cursor
        ))),
    }
}

/// Read the metadata once, leaving only the kind as JSON for replay.
/// Keep the complete object on the general path so malformed rows still
/// report errors in the same order as deserializing the stored event.
#[cfg(not(target_arch = "wasm32"))]
enum JournalPayload {
    Parsed {
        cursor: u64,
        timestamp: DateTime<Utc>,
        mob_id: MobId,
        kind: Value,
    },
    Json(Value),
}

#[cfg(not(target_arch = "wasm32"))]
impl JournalPayload {
    fn kind(&self) -> Option<&Value> {
        match self {
            Self::Parsed { kind, .. } => Some(kind),
            Self::Json(value) => value.get("kind"),
        }
    }

    fn kind_mut(&mut self) -> Option<&mut Value> {
        match self {
            Self::Parsed { kind, .. } => Some(kind),
            Self::Json(value) => value.get_mut("kind"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<'de> Deserialize<'de> for JournalPayload {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Field {
            Cursor,
            Timestamp,
            MobId,
            Kind,
            #[serde(other)]
            Other,
        }
        struct Payload;
        impl<'de> serde::de::Visitor<'de> for Payload {
            type Value = JournalPayload;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a stored journal payload")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error as _;
                let (mut cursor, mut timestamp, mut mob_id, mut kind) = (None, None, None, None);
                while let Some(key) = map.next_key::<Field>()? {
                    match key {
                        Field::Cursor => cursor = Some(map.next_value()?),
                        Field::Timestamp => timestamp = Some(map.next_value()?),
                        Field::MobId => mob_id = Some(map.next_value()?),
                        Field::Kind => kind = Some(map.next_value()?),
                        Field::Other => {
                            // A special first key can change how Value interprets
                            // the object. Let the general reader handle those rows.
                            if cursor.is_none()
                                && timestamp.is_none()
                                && mob_id.is_none()
                                && kind.is_none()
                            {
                                return Err(A::Error::custom("unrecognized first payload key"));
                            }
                            map.next_value::<Value>()?;
                        }
                    }
                }
                Ok(JournalPayload::Parsed {
                    cursor: cursor.ok_or_else(|| A::Error::missing_field("cursor"))?,
                    timestamp: timestamp.ok_or_else(|| A::Error::missing_field("timestamp"))?,
                    mob_id: mob_id.ok_or_else(|| A::Error::missing_field("mob_id"))?,
                    kind: kind.ok_or_else(|| A::Error::missing_field("kind"))?,
                })
            }
        }
        de.deserialize_map(Payload)
    }
}

/// Read the envelope without allocating another object and its keys.
/// Keep the last value of each duplicate key. Parse every value, including
/// unknown fields, before checking the schema or the payload.
#[cfg(not(target_arch = "wasm32"))]
fn stored_journal_envelope(
    bytes: &[u8],
) -> Result<(u64, Option<JournalPayload>), serde_json::Error> {
    #[derive(Deserialize)]
    #[serde(field_identifier, rename_all = "snake_case")]
    enum Field {
        SchemaVersion,
        Event,
        #[serde(other)]
        Other,
    }

    struct Envelope;

    impl<'de> serde::de::Visitor<'de> for Envelope {
        type Value = (Option<Value>, Option<JournalPayload>);

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a stored mob event envelope")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut version = None;
            let mut event = None;
            while let Some(key) = map.next_key::<Field>()? {
                match key {
                    Field::SchemaVersion => version = Some(map.next_value()?),
                    Field::Event => event = Some(map.next_value()?),
                    Field::Other => {
                        map.next_value::<Value>()?;
                    }
                }
            }
            Ok((version, event))
        }
    }

    // Both key orders occur in stored rows. Leave any other first key
    // to Value, which can give special meaning to a map's first key.
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let (version, event) = if (bytes.starts_with(br#"{"event""#)
        || bytes.starts_with(br#"{"schema_version""#))
        && let Ok(fields) = serde::Deserializer::deserialize_map(&mut de, Envelope)
    {
        de.end()?;
        fields
    } else {
        // Reparse failed metadata as JSON before the existing version,
        // replay-field and typed-value checks choose the diagnostic.
        let mut encoded: Value = serde_json::from_slice(bytes)?;
        let object = encoded.as_object_mut().ok_or_else(|| {
            stored_mob_event_format_error("stored mob event envelope must be an object")
        })?;
        (
            object.remove("schema_version"),
            object.remove("event").map(JournalPayload::Json),
        )
    };
    let schema_version = version.and_then(|value| value.as_u64()).ok_or_else(|| {
        stored_mob_event_format_error(
            "stored mob event missing schema_version; pre-0.6 mob event history is unsupported",
        )
    })?;
    Ok((schema_version, event))
}

/// Decode a stored journal row: an event, restoring internal replay-only
/// fields that are not part of the public event contract, or a host's
/// record. A row whose kind this build knows as neither is refused by the
/// event decode, as before.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn decode_stored_journal_row(
    bytes: &[u8],
) -> Result<StoredJournalRow, serde_json::Error> {
    let (schema_version, event) = stored_journal_envelope(bytes)?;
    let kind = event.as_ref().and_then(JournalPayload::kind);
    let tag = kind
        .and_then(|kind| kind.get("type"))
        .and_then(Value::as_str);
    let initial_turn = match kind.and_then(|kind| kind.get("kickoff_as_initial_turn")) {
        None => false,
        Some(Value::Bool(true)) if tag == Some("member_spawned") => true,
        Some(_) => {
            return Err(stored_mob_event_format_error(
                "invalid initial-turn membership marker",
            ));
        }
    };
    let expected_schema_version = if initial_turn {
        INITIAL_TURN_MEMBERSHIP_VERSION
    } else {
        stored_mob_event_schema_version_for_type(tag)
    };
    // The typed record below determines whether the reset version is
    // required. Never admit it for another kind (including host records).
    let possible_reset = schema_version == u64::from(SELECTED_MODEL_RESET_VERSION)
        && matches!(tag, Some("member_spawned" | "member_retirement_started"));
    if !possible_reset && schema_version != u64::from(expected_schema_version) {
        return Err(stored_mob_event_format_error(format!(
            "unsupported stored mob event schema_version={schema_version}; expected {expected_schema_version}",
        )));
    }
    // Cache the tag checks before taking ownership of the payload. Replay
    // fields never modify the type tag, even when removing other keys.
    let is_record = tag.is_some_and(|kind_type| MOB_JOURNAL_RECORD_TYPES.contains(&kind_type));
    let is_spawned = tag == Some("member_spawned");
    let is_recovered = tag == Some("member_session_binding_recovered");
    let is_retiring = tag == Some("member_retirement_started");
    let is_retired = tag == Some("member_retired");
    let is_abandoned = tag == Some("respawn_topology_abandoned");
    let is_instruction = tag == Some("operator_instruction_committed");
    let mut value = event
        .ok_or_else(|| stored_mob_event_format_error("stored mob event missing event payload"))?;
    // A host's record is told from an event by its type tag alone. A tag
    // that is neither goes on to the event decode, which refuses it.
    if is_record {
        return decode_stored_mob_journal_record(value).map(StoredJournalRow::Record);
    }
    let kind = value
        .kind_mut()
        .and_then(Value::as_object_mut)
        .ok_or_else(|| stored_mob_event_format_error("stored mob event kind must be an object"))?;
    let operator_instruction_body = if is_instruction {
        kind.remove("body")
    } else {
        None
    }
    .map(serde_json::from_value::<String>)
    .transpose()?;
    let bridge_member_ref = kind
        .remove("bridge_member_ref")
        .map(serde_json::from_value)
        .transpose()?;
    let identity_intent_authority_digest = if is_spawned {
        kind.remove("identity_intent_authority_digest")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let placed_spawn_id = kind
        .remove("placed_spawn_id")
        .map(serde_json::from_value)
        .transpose()?;
    let spawned_member_peer_endpoint = if is_spawned {
        kind.remove("member_peer_endpoint")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let spawned_direct_member_fence = if is_spawned {
        kind.remove("direct_member_fence")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    kind.remove("kickoff_as_initial_turn");
    let spawned_kickoff_prompt = if is_spawned {
        kind.remove("kickoff_prompt")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let spawned_seat_session_unborn = if is_spawned {
        kind.remove("seat_session_unborn")
    } else {
        None
    }
    .map(serde_json::from_value::<bool>)
    .transpose()?
    .unwrap_or(false);
    let spawned_dispatch_admission_lineage = if is_spawned {
        kind.remove("dispatch_admission_lineage")
    } else {
        None
    }
    .map(serde_json::from_value::<bool>)
    .transpose()?
    .unwrap_or(false);
    // A value this build cannot read is the default: the notices are sent.
    let spawned_kickoff_notices = if is_spawned {
        kind.remove("kickoff_notices")
    } else {
        None
    }
    .and_then(|stored| serde_json::from_value::<crate::KickoffNotices>(stored).ok())
    .unwrap_or_default();
    let spawned_instruction_lineage_root = if is_spawned {
        kind.remove("instruction_lineage_root")
    } else {
        None
    }
    .map(serde_json::from_value::<Option<AgentIdentity>>)
    .transpose()?
    .flatten();
    let spawned_seat_lineage = if is_spawned {
        kind.remove("seat_lineage")
    } else {
        None
    }
    .map(serde_json::from_value::<Option<crate::runtime::StoredSeatLineage>>)
    .transpose()?
    .flatten();
    let spawned_seat_build_inputs = if is_spawned {
        kind.remove("seat_build_inputs")
    } else {
        None
    }
    .map(serde_json::from_value::<crate::runtime::SeatBuildInputs>)
    .transpose()?;
    let recovered_seat_session_born = if is_recovered {
        kind.remove("seat_session_born")
    } else {
        None
    }
    .map(serde_json::from_value::<bool>)
    .transpose()?
    .unwrap_or(false);
    // An origin this build does not know (a row a later release wrote) is
    // kept as its stored token: the replay reserves the identity's name as
    // unreadable, and an encode writes the token back.
    let stored_identity_entry = if is_spawned || is_recovered {
        kind.remove("identity_entry")
    } else {
        None
    }
    .map(serde_json::from_value::<String>)
    .transpose()?;
    let spawned_resume_from_role = if is_spawned {
        kind.remove("resume_from_role")
    } else {
        None
    }
    .map(serde_json::from_value::<ProfileName>)
    .transpose()?;
    let recovered_bridge_session_id = if is_recovered {
        kind.remove("bridge_session_id")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let recovered_member_peer_endpoint = if is_recovered {
        kind.remove("member_peer_endpoint")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let respawn_topology_abandoned_private = if is_abandoned {
        let agent_runtime_id = kind.remove("agent_runtime_id");
        let fence_token = kind.remove("fence_token");
        match (agent_runtime_id, fence_token) {
            (Some(agent_runtime_id), Some(fence_token)) => Some((
                serde_json::from_value::<AgentRuntimeId>(agent_runtime_id)?,
                serde_json::from_value::<FenceToken>(fence_token)?,
            )),
            (None, None) => {
                return Err(stored_mob_event_format_error(
                    "stored RespawnTopologyAbandoned missing exact agent_runtime_id and fence_token",
                ));
            }
            (None, Some(_)) => {
                return Err(stored_mob_event_format_error(
                    "stored RespawnTopologyAbandoned missing exact agent_runtime_id",
                ));
            }
            (Some(_), None) => {
                return Err(stored_mob_event_format_error(
                    "stored RespawnTopologyAbandoned missing exact fence_token",
                ));
            }
        }
    } else {
        None
    };
    let retiring_peer_endpoint = if is_retiring {
        kind.remove("retiring_peer_endpoint")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?;
    let preserve_machine_topology = if is_retiring {
        kind.remove("preserve_machine_topology")
    } else {
        None
    }
    .map(serde_json::from_value)
    .transpose()?
    .unwrap_or(false);
    // A rotation record this build cannot read fails the decode, typed: its
    // retirement never replays as a plain one, which would end the member.
    let retirement_rotation = if is_retiring {
        kind.remove("rotation")
    } else {
        None
    }
    .map(crate::runtime::MemberRotationRecord::from_stored)
    .transpose()?;
    // A cause this build does not know (a row a later release wrote) replays
    // as a retirement the seal did not start.
    let retirement_cause = if is_retiring {
        kind.remove("cause")
    } else {
        None
    }
    .map(serde_json::from_value::<String>)
    .transpose()?
    .and_then(|token| crate::runtime::MemberRetirementCause::from_stored(&token));
    let spawned_history_unavailable = if is_spawned {
        kind.remove("history_unavailable")
    } else {
        None
    }
    .map(serde_json::from_value::<crate::runtime::HistoryUnavailable>)
    .transpose()?;
    // A row written before the key, or by a reader that predates it, decodes
    // as a retirement that archived nothing.
    let retired_session_archived = if is_retired {
        kind.remove("session_archived")
    } else {
        None
    }
    .map(serde_json::from_value::<bool>)
    .transpose()?
    .unwrap_or(false);
    // What seated a MemberSpawned row's incarnation when a rotation did, and
    // a MemberRetired row's facts, for the member lifecycle journal read: a
    // row written before them reads them absent, and a fact this build
    // cannot read (a later release's value or shape) reads as absent, so the
    // row decodes. The replay reads none of them.
    let spawned_seat_rotation = if is_spawned {
        kind.remove("seat_rotation")
    } else {
        None
    }
    .and_then(|seat_rotation| crate::runtime::SeatRotation::from_stored(&seat_rotation));
    // The session a MemberSpawned row's seat effect named when its member
    // ref carries none (a placed member's), for the journal read only: a
    // form this build cannot read reads as absent.
    let spawned_seat_session = if is_spawned {
        kind.remove("seat_session")
    } else {
        None
    }
    .and_then(|session| serde_json::from_value::<SessionId>(session).ok());
    // The decision whose approval branch a MemberSpawned row seats (the
    // member's typed creation source): a value this build cannot read reads
    // as absent, so the member is no branch here and is never adopted as one.
    let spawned_approval_branch = if is_spawned {
        kind.remove("approval_branch")
    } else {
        None
    }
    .and_then(|decision| {
        decision
            .as_str()
            .and_then(|decision| meerkat_core::approval::decision::DecisionId::new(decision).ok())
    });
    let retired_facts = is_retired.then(|| MemberRetiredFacts::take_stored(kind));
    let mut event: MobEvent = match value {
        JournalPayload::Parsed {
            cursor,
            timestamp,
            mob_id,
            kind,
        } => MobEvent {
            cursor,
            timestamp,
            mob_id,
            kind: serde_json::from_value(kind)?,
        },
        JournalPayload::Json(value) => serde_json::from_value(value)?,
    };
    if let Some(body) = operator_instruction_body {
        event.kind.set_operator_instruction_body(body);
    }
    if let Some(bridge_member_ref) = bridge_member_ref
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.bridge_member_ref = Some(bridge_member_ref);
    }
    if let Some(authority_digest) = identity_intent_authority_digest
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.identity_intent_authority_digest = Some(authority_digest);
    }
    if let Some(placed_spawn_id) = placed_spawn_id
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.placed_spawn_id = Some(placed_spawn_id);
    }
    if let Some(member_peer_endpoint) = spawned_member_peer_endpoint
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.member_peer_endpoint = Some(member_peer_endpoint);
    }
    if let Some(direct_member_fence) = spawned_direct_member_fence
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.direct_member_fence = Some(direct_member_fence);
    }
    if let Some(member_spawned) = event.kind.member_spawned_mut() {
        member_spawned.kickoff_prompt = if initial_turn {
            if member_spawned.runtime_mode != MobRuntimeMode::TurnDriven {
                return Err(stored_mob_event_format_error(
                    "an initial-turn kickoff requires a turn-driven member",
                ));
            }
            let prompt = spawned_kickoff_prompt.ok_or_else(|| {
                stored_mob_event_format_error(
                    "initial-turn membership is missing its first message",
                )
            })?;
            Some(RecordedKickoffPrompt::InitialTurn(prompt))
        } else {
            spawned_kickoff_prompt.map(RecordedKickoffPrompt::Direct)
        };
    }
    if let Some(bridge_session_id) = recovered_bridge_session_id
        && let Some(recovered) = event.kind.member_session_binding_recovered_mut()
    {
        recovered.bridge_session_id = Some(bridge_session_id);
    }
    if let Some(member_peer_endpoint) = recovered_member_peer_endpoint
        && let Some(recovered) = event.kind.member_session_binding_recovered_mut()
    {
        recovered.member_peer_endpoint = Some(member_peer_endpoint);
    }
    if spawned_seat_session_unborn && let Some(member_spawned) = event.kind.member_spawned_mut() {
        member_spawned.seat_session_unborn = true;
    }
    if spawned_dispatch_admission_lineage
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.dispatch_admission_lineage = true;
    }
    if !spawned_kickoff_notices.tells_wired_peers()
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.kickoff_notices = spawned_kickoff_notices;
    }
    if let Some(root) = spawned_instruction_lineage_root
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.instruction_lineage_root = Some(root);
    }
    if let Some(seat_lineage) = spawned_seat_lineage
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.seat_lineage = Some(seat_lineage);
    }
    if let Some(seat_build_inputs) = spawned_seat_build_inputs
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.seat_build_inputs = Some(seat_build_inputs);
    }
    if recovered_seat_session_born
        && let Some(recovered) = event.kind.member_session_binding_recovered_mut()
    {
        recovered.seat_session_born = true;
    }
    if let Some(token) = stored_identity_entry {
        let origin = crate::runtime::IdentityEntryOrigin::from_stored(&token);
        let unknown = origin.is_none().then_some(token);
        if let Some(member_spawned) = event.kind.member_spawned_mut() {
            member_spawned.identity_entry = origin;
            member_spawned.unknown_identity_entry = unknown;
        } else if let Some(recovered) = event.kind.member_session_binding_recovered_mut() {
            recovered.identity_entry = origin;
            recovered.unknown_identity_entry = unknown;
        }
    }
    if let Some(resume_from_role) = spawned_resume_from_role
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.resume_from_role = Some(resume_from_role);
    }
    if let Some((agent_runtime_id, fence_token)) = respawn_topology_abandoned_private {
        event
            .kind
            .set_respawn_topology_abandoned_correlation(agent_runtime_id, fence_token)?;
    }
    if let Some(retiring_peer_endpoint) = retiring_peer_endpoint {
        event
            .kind
            .set_retiring_peer_endpoint(retiring_peer_endpoint)?;
    }
    if preserve_machine_topology {
        event
            .kind
            .set_preserve_machine_topology(preserve_machine_topology)?;
    }
    if let Some(rotation) = retirement_rotation {
        event.kind.set_retirement_rotation(rotation)?;
    }
    if let Some(cause) = retirement_cause {
        event.kind.set_retirement_cause(cause)?;
    }
    if let Some(history_unavailable) = spawned_history_unavailable
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.history_unavailable = Some(history_unavailable);
    }
    if retired_session_archived {
        event.kind.set_retired_session_archived(true)?;
    }
    if let Some(seat_rotation) = spawned_seat_rotation
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.seat_rotation = Some(seat_rotation);
    }
    if let Some(seat_session) = spawned_seat_session
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.seat_session = Some(seat_session);
    }
    if let Some(decision) = spawned_approval_branch
        && let Some(member_spawned) = event.kind.member_spawned_mut()
    {
        member_spawned.approval_branch = Some(decision);
    }
    if let Some(facts) = retired_facts
        && let Some(stored) = event.kind.retired_facts_mut()
    {
        *stored = facts;
    }
    if u64::from(stored_mob_event_schema_version(&event.kind)) != schema_version {
        return Err(stored_mob_event_format_error(
            "stored membership version does not match its build inputs",
        ));
    }
    Ok(StoredJournalRow::Event(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::MobDefinition;
    use crate::profile::{Profile, ProfileBinding, ToolConfig};
    use serde_json::json;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn sample_definition() -> MobDefinition {
        let mut definition = MobDefinition::explicit("test-mob");
        definition.profiles.insert(
            ProfileName::from("worker"),
            ProfileBinding::Inline(Box::new(Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: vec![],
                tools: ToolConfig::default(),
                peer_description: "A worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        definition
    }

    fn roundtrip(kind: &MobEventKind) {
        let json = serde_json::to_string(kind).unwrap();
        let parsed: MobEventKind = serde_json::from_str(&json).unwrap();
        assert_eq!(&parsed, kind);
    }

    #[test]
    fn test_mob_created_roundtrip() {
        roundtrip(&MobEventKind::MobCreated {
            definition: Box::new(sample_definition()),
        });
    }

    #[test]
    fn test_mob_definition_updated_roundtrip() {
        roundtrip(&MobEventKind::MobDefinitionUpdated {
            epoch: 2,
            definition: Box::new(sample_definition()),
        });
    }

    #[test]
    fn test_mob_owner_bridge_session_bound_roundtrip() {
        roundtrip(&MobEventKind::MobOwnerBridgeSessionBound {
            bridge_session_id: SessionId::from_uuid(Uuid::nil()),
            destroy_on_owner_archive: true,
            implicit_delegation_mob: true,
        });
    }

    #[test]
    fn test_stored_mob_event_roundtrip_preserves_owner_bridge_session_bound() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id: sid.clone(),
                destroy_on_owner_archive: true,
                implicit_delegation_mob: true,
            },
        };

        let encoded = encode_stored_mob_event(&event).unwrap();
        let decoded = decode_stored_mob_event(&encoded).unwrap();

        match decoded.kind {
            MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id,
                destroy_on_owner_archive,
                implicit_delegation_mob,
            } => {
                assert_eq!(bridge_session_id, sid);
                assert!(destroy_on_owner_archive);
                assert!(implicit_delegation_mob);
            }
            other => panic!("expected MobOwnerBridgeSessionBound, got {other:?}"),
        }
    }

    /// The keep's record goes through the journal's row codec and comes back
    /// as the record; the event decode does not answer it.
    #[test]
    fn test_mob_owner_archive_cleanup_cleared_roundtrip() {
        let record = MobJournalRecord {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        };
        let encoded = encode_stored_mob_journal_record(&record).unwrap();
        match decode_stored_journal_row(&encoded).unwrap() {
            StoredJournalRow::Record(decoded) => assert_eq!(decoded, record),
            StoredJournalRow::Event(event) => panic!("a record decoded as an event: {event:?}"),
        }
        assert!(
            decode_stored_mob_event(&encoded).is_err(),
            "a record is not answered as an event"
        );
    }

    /// The stored bytes of the record the host's keep of a mob writes: its
    /// type tag, in the envelope and at the stored version of the events
    /// beside it. They are the bytes the kind had while it was an event
    /// kind. A release that reads these bytes without knowing the tag
    /// refuses them, which the last assertion shows for a tag this release
    /// does not know either.
    #[test]
    fn test_stored_mob_owner_archive_cleanup_cleared_bytes() {
        let record = MobJournalRecord {
            cursor: 7,
            timestamp: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                .unwrap()
                .with_timezone(&Utc),
            mob_id: MobId::from("test-mob"),
            kind: MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        };

        let encoded = encode_stored_mob_journal_record(&record).unwrap();
        assert_eq!(
            String::from_utf8(encoded.clone()).unwrap(),
            r#"{"event":{"cursor":7,"kind":{"type":"mob_owner_archive_cleanup_cleared"},"mob_id":"test-mob","timestamp":"2026-01-02T03:04:05Z"},"schema_version":9}"#,
            "the stored bytes of the record"
        );
        let stored: Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            stored,
            serde_json::json!({
                "schema_version": 9,
                "event": {
                    "cursor": 7,
                    "timestamp": "2026-01-02T03:04:05Z",
                    "mob_id": "test-mob",
                    "kind": { "type": "mob_owner_archive_cleanup_cleared" }
                }
            }),
            "the stored form of the record"
        );
        match decode_stored_journal_row(&encoded).unwrap() {
            StoredJournalRow::Record(decoded) => {
                assert_eq!(decoded, record, "the stored bytes decode to the record");
            }
            StoredJournalRow::Event(event) => panic!("the row decoded as an event: {event:?}"),
        }
        assert_eq!(
            MOB_JOURNAL_RECORD_TYPES,
            [
                stored["event"]["kind"]["type"].as_str().unwrap(),
                "member_operation_owner_recorded",
            ],
            "the tags that tell a record from an event are the records' stored tags: the \
             keep's, and that of a record of a member's operation owner"
        );

        let mut unknown = stored;
        unknown["event"]["kind"]["type"] = Value::String("a_kind_no_release_knows".to_string());
        let refused = decode_stored_journal_row(&serde_json::to_vec(&unknown).unwrap());
        assert!(
            refused.is_err(),
            "a stored row of an unknown kind is refused, not skipped"
        );
    }

    /// The stored bytes of a record of a member's operation owner, as
    /// literals, for each word it can record and a fixed session: what the
    /// journal holds on disk for such a row, byte for byte.
    #[test]
    fn test_stored_member_operation_owner_record_byte_literals() {
        let session = SessionId::parse("01a232e4-3e5b-7309-92aa-e1d78035fd7b").unwrap();
        let member = AgentIdentity::from("worker");
        for (record, literal) in [
            (
                MemberOperationOwnerRecord::OwnerEnded,
                r#"{"event":{"cursor":7,"kind":{"agent_identity":"worker","operation_owner_member_session_id":"01a232e4-3e5b-7309-92aa-e1d78035fd7b","record":"owner_ended","type":"member_operation_owner_recorded"},"mob_id":"test-mob","timestamp":"2026-01-02T03:04:05Z"},"schema_version":9}"#,
            ),
            (
                MemberOperationOwnerRecord::Released,
                r#"{"event":{"cursor":7,"kind":{"agent_identity":"worker","operation_owner_member_session_id":"01a232e4-3e5b-7309-92aa-e1d78035fd7b","record":"released","type":"member_operation_owner_recorded"},"mob_id":"test-mob","timestamp":"2026-01-02T03:04:05Z"},"schema_version":9}"#,
            ),
            (
                MemberOperationOwnerRecord::OwnerEndNotApplied,
                r#"{"event":{"cursor":7,"kind":{"agent_identity":"worker","operation_owner_member_session_id":"01a232e4-3e5b-7309-92aa-e1d78035fd7b","record":"owner_end_not_applied","type":"member_operation_owner_recorded"},"mob_id":"test-mob","timestamp":"2026-01-02T03:04:05Z"},"schema_version":9}"#,
            ),
        ] {
            let record = MobJournalRecord {
                cursor: 7,
                timestamp: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                    .unwrap()
                    .with_timezone(&Utc),
                mob_id: MobId::from("test-mob"),
                kind: MobJournalRecordKind::MemberOperationOwnerRecorded(
                    MemberOperationOwnerJournalRecord::new(member.clone(), record, session.clone()),
                ),
            };
            let encoded = encode_stored_mob_journal_record(&record).unwrap();
            assert_eq!(
                String::from_utf8(encoded.clone()).unwrap(),
                literal,
                "the stored bytes of the record that says {:?}",
                record.kind
            );
            let StoredJournalRow::Record(decoded) = decode_stored_journal_row(&encoded).unwrap()
            else {
                panic!("the stored row is a record, not an event");
            };
            assert_eq!(decoded, record, "the stored bytes decode to the record");
        }
    }

    /// The stored bytes of a record of a member's operation owner, for each
    /// word it can record: its type tag, the member, the word, and the
    /// session the member sat on, which only the stored form holds. The
    /// public form holds no session. A stored word this build does not know
    /// decodes with its member and the word kept; a payload that does not
    /// parse is refused, not skipped.
    #[test]
    fn test_stored_member_operation_owner_recorded_bytes() {
        let session = SessionId::new();
        let member = AgentIdentity::from("worker");
        for (record, word) in [
            (MemberOperationOwnerRecord::OwnerEnded, "owner_ended"),
            (MemberOperationOwnerRecord::Released, "released"),
            (
                MemberOperationOwnerRecord::OwnerEndNotApplied,
                "owner_end_not_applied",
            ),
        ] {
            let stored_record = MobJournalRecord {
                cursor: 7,
                timestamp: chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
                    .unwrap()
                    .with_timezone(&Utc),
                mob_id: MobId::from("test-mob"),
                kind: MobJournalRecordKind::MemberOperationOwnerRecorded(
                    MemberOperationOwnerJournalRecord::new(member.clone(), record, session.clone()),
                ),
            };
            let decode_record = |bytes: &[u8]| match decode_stored_journal_row(bytes) {
                Ok(StoredJournalRow::Record(record)) => Ok(record),
                Ok(StoredJournalRow::Event(event)) => {
                    panic!("the stored row is a record, not the event {event:?}")
                }
                Err(error) => Err(error),
            };

            let encoded = encode_stored_mob_journal_record(&stored_record).unwrap();
            let stored: Value = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(
                stored,
                serde_json::json!({
                    "schema_version": 9,
                    "event": {
                        "cursor": 7,
                        "timestamp": "2026-01-02T03:04:05Z",
                        "mob_id": "test-mob",
                        "kind": {
                            "type": "member_operation_owner_recorded",
                            "agent_identity": serde_json::to_value(&member).unwrap(),
                            "record": word,
                            "operation_owner_member_session_id":
                                serde_json::to_value(&session).unwrap(),
                        }
                    }
                }),
                "the stored form of the record that says {word}"
            );
            let decoded = decode_record(&encoded).unwrap();
            assert_eq!(
                decoded, stored_record,
                "the stored bytes decode to the record, its session included"
            );
            assert_eq!(
                serde_json::to_value(&stored_record.kind).unwrap(),
                serde_json::json!({
                    "type": "member_operation_owner_recorded",
                    "agent_identity": serde_json::to_value(&member).unwrap(),
                    "record": word,
                }),
                "the public form holds no session"
            );

            // A stored row that holds no session decodes with none: the
            // replay reads it closed (an end marks the member's session at
            // that point of the replay; a release or a not-applied end
            // removes nothing).
            let mut without_session = stored.clone();
            without_session["event"]["kind"]
                .as_object_mut()
                .unwrap()
                .remove("operation_owner_member_session_id");
            let decoded = decode_record(&serde_json::to_vec(&without_session).unwrap()).unwrap();
            let MobJournalRecordKind::MemberOperationOwnerRecorded(recorded) = &decoded.kind else {
                panic!("a row without a session decodes to the same kind");
            };
            assert_eq!(
                (recorded.record, recorded.session_id()),
                (record, None),
                "a stored row without a session decodes with none"
            );

            // A stored word this build does not know (a later release's)
            // decodes with the member it is about and the word kept as
            // stored; the public word reads as an ended owner. It is written
            // back byte for byte.
            let mut unknown = stored.clone();
            unknown["event"]["kind"]["record"] =
                Value::String("a_word_no_release_knows".to_string());
            let unknown_bytes = serde_json::to_vec(&unknown).unwrap();
            let decoded = decode_record(&unknown_bytes).unwrap();
            let MobJournalRecordKind::MemberOperationOwnerRecorded(recorded) = &decoded.kind else {
                panic!("a row of an unknown word decodes to the same kind");
            };
            assert_eq!(
                (
                    &recorded.agent_identity,
                    recorded.record,
                    recorded.unknown_word(),
                    recorded.session_id(),
                ),
                (
                    &member,
                    MemberOperationOwnerRecord::OwnerEnded,
                    Some("a_word_no_release_knows"),
                    Some(&session),
                ),
                "a stored record of an unknown word decodes with its member, the word kept"
            );
            assert_eq!(
                encode_stored_mob_journal_record(&decoded).unwrap(),
                unknown_bytes,
                "and is written back as it was stored"
            );
            assert_eq!(
                serde_json::to_value(&decoded.kind).unwrap(),
                serde_json::json!({
                    "type": "member_operation_owner_recorded",
                    "agent_identity": serde_json::to_value(&member).unwrap(),
                    "record": "owner_ended",
                }),
                "the public form of a record of an unknown word says owner_ended: a public \
                 reader cannot tell it from a recorded end"
            );

            // A payload that does not parse is refused, not skipped: a word
            // that is no string, and a member that is no identity.
            for (key, value) in [
                ("record", serde_json::json!({"a": "map"})),
                ("agent_identity", serde_json::json!(7)),
            ] {
                let mut unparsable = stored.clone();
                unparsable["event"]["kind"][key] = value;
                let refused = decode_record(&serde_json::to_vec(&unparsable).unwrap());
                assert!(
                    refused.is_err(),
                    "a stored record whose {key} does not parse is refused, not skipped"
                );
            }
        }
    }

    #[test]
    fn test_mob_completed_roundtrip() {
        roundtrip(&MobEventKind::MobCompleted);
    }

    #[test]
    fn test_mob_destroying_roundtrip() {
        roundtrip(&MobEventKind::MobDestroying);
    }

    #[test]
    fn test_mob_destroy_storage_finalizing_roundtrip() {
        roundtrip(&MobEventKind::MobDestroyStorageFinalizing);
    }

    #[test]
    fn test_mob_reset_roundtrip() {
        roundtrip(&MobEventKind::MobReset);
    }

    #[test]
    fn test_flow_variants_roundtrip() {
        let run_id = RunId::new();
        let flow_id = FlowId::from("flow-a");
        let step_id = StepId::from("step-a");
        let runtime_id = AgentRuntimeId::initial(AgentIdentity::from("worker-1"));
        let escalated_identity = AgentIdentity::from("worker-1");

        roundtrip(&MobEventKind::FlowStarted {
            run_id: run_id.clone(),
            flow_id: flow_id.clone(),
            params: serde_json::json!({"k":"v"}),
        });
        roundtrip(&MobEventKind::FlowCompleted {
            run_id: run_id.clone(),
            flow_id: flow_id.clone(),
            structured_output: Some(serde_json::json!({
                "steps": {
                    "step-a": {
                        "ok": true
                    }
                }
            })),
        });
        roundtrip(&MobEventKind::FlowFailed {
            run_id: run_id.clone(),
            flow_id: flow_id.clone(),
            cause: FlowFailureClass::StepError,
            reason: "boom".to_string(),
        });
        roundtrip(&MobEventKind::FlowCanceled {
            run_id: run_id.clone(),
            flow_id: flow_id.clone(),
            cause: Some(FlowCancelClass::ExecutionCustodyLost),
        });
        roundtrip(&MobEventKind::StepDispatched {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            target: runtime_id.clone(),
        });
        roundtrip(&MobEventKind::StepTargetCompleted {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            target: runtime_id.clone(),
            output: Some(serde_json::json!({"ok": true})),
            remote_turn_obligation: None,
        });
        roundtrip(&MobEventKind::StepTargetFailed {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            target: runtime_id.clone(),
            reason: "fail".to_string(),
            remote_turn_obligation: None,
            error_report: None,
            error: None,
        });
        roundtrip(&MobEventKind::StepCompleted {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
        });
        roundtrip(&MobEventKind::StepFailed {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            reason: "timeout after 1000ms".to_string(),
        });
        roundtrip(&MobEventKind::StepSkipped {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            reason: "branch lost".to_string(),
        });
        roundtrip(&MobEventKind::TopologyViolation {
            from_role: ProfileName::from("lead"),
            to_role: ProfileName::from("worker"),
        });
        roundtrip(&MobEventKind::SupervisorEscalation {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            escalated_to: escalated_identity,
        });
        roundtrip(&MobEventKind::SupervisorEscalationFailed {
            run_id,
            step_id,
            reason: "no active supervisor member for role 'auditor'".to_string(),
        });
        roundtrip(&MobEventKind::OrchestratorResumeNotificationFailed {
            member_id: AgentIdentity::from("lead-1"),
            session_id: SessionId::new(),
            reason: "start_turn failed".to_string(),
        });
    }

    #[test]
    fn test_members_wired_roundtrip() {
        roundtrip(&MobEventKind::MembersWired {
            a: AgentIdentity::from("l-1"),
            b: AgentIdentity::from("w-2"),
        });
    }

    #[test]
    fn test_members_wired_batch_roundtrip() {
        roundtrip(&MobEventKind::MembersWiredBatch {
            edges: vec![
                MemberWireEdge {
                    a: AgentIdentity::from("l-1"),
                    b: AgentIdentity::from("w-2"),
                },
                MemberWireEdge {
                    a: AgentIdentity::from("l-1"),
                    b: AgentIdentity::from("w-3"),
                },
            ],
        });
    }

    #[test]
    fn test_members_unwired_roundtrip() {
        roundtrip(&MobEventKind::MembersUnwired {
            a: AgentIdentity::from("l-1"),
            b: AgentIdentity::from("w-2"),
        });
    }

    #[test]
    fn test_external_peer_wired_roundtrip() {
        let pubkey = [8u8; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let spec = TrustedPeerDescriptor::unsigned_with_pubkey(
            "remote-mob/worker/agent-b",
            peer_id.to_string(),
            pubkey,
            "inproc://remote-mob/worker/agent-b",
        )
        .expect("valid external peer");
        roundtrip(&MobEventKind::ExternalPeerWired {
            local: AgentIdentity::from("l-1"),
            spec,
        });
    }

    #[test]
    fn test_external_peer_unwired_roundtrip() {
        roundtrip(&MobEventKind::ExternalPeerUnwired {
            local: AgentIdentity::from("l-1"),
            peer_name: PeerName::new("remote-mob/worker/agent-b").unwrap(),
        });
    }

    #[test]
    fn test_operator_action_recorded_roundtrip() {
        roundtrip(&MobEventKind::OperatorActionRecorded {
            tool_name: "mob_create".to_string(),
            principal_token: OpaquePrincipalToken::new("opaque-principal"),
            caller_provenance: Some(
                MobToolCallerProvenance::new()
                    .with_session_id(SessionId::from_uuid(Uuid::nil()))
                    .with_mob_id("test-mob")
                    .with_member_id("lead-1"),
            ),
            audit_invocation_id: Some("audit-123".to_string()),
        });
    }

    #[test]
    fn test_mob_event_full_roundtrip() {
        let event = MobEvent {
            cursor: 42,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MobCompleted,
        };
        let json = serde_json::to_string(&event).unwrap();
        let parsed: MobEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.cursor, 42);
        assert_eq!(parsed.mob_id.as_str(), "test-mob");
    }

    #[test]
    fn test_member_ref_rejects_legacy_session_only_payload() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let parsed = serde_json::from_value::<MemberRef>(json!({
            "session_id": sid,
        }));
        assert!(parsed.is_err());

        // The legacy dual-key spelling is rejected too: `session_id` is not
        // an accepted fallback for the canonical `bridge_session_id`.
        let parsed = serde_json::from_value::<MemberRef>(json!({
            "kind": "session",
            "session_id": sid,
        }));
        assert!(parsed.is_err());
    }

    #[test]
    fn test_member_ref_serializes_deterministically() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let member_ref = MemberRef::from_bridge_session_id(sid);

        let first = serde_json::to_string(&member_ref).unwrap();
        let second = serde_json::to_string(&member_ref).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            first,
            r#"{"kind":"session","bridge_session_id":"00000000-0000-0000-0000-000000000000"}"#
        );
    }

    #[test]
    fn test_member_ref_deserializes_bridge_session_only_payload() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let parsed: MemberRef = serde_json::from_value(json!({
            "kind": "session",
            "bridge_session_id": sid,
        }))
        .unwrap();

        assert_eq!(parsed, MemberRef::from_bridge_session_id(sid));
    }

    #[test]
    fn test_member_ref_roundtrip_backend_peer() {
        let member_ref = MemberRef::BackendPeer {
            peer_id: "peer-123".to_string(),
            address: "https://backend.example/peers/peer-123".to_string(),
            pubkey: [9u8; 32],
            bootstrap_token: None,
            session_id: Some(SessionId::from_uuid(Uuid::nil())),
        };

        let json = serde_json::to_string(&member_ref).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            value["bridge_session_id"],
            "00000000-0000-0000-0000-000000000000"
        );
        let parsed: MemberRef = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, member_ref);
    }

    #[test]
    fn test_member_ref_backend_peer_omits_bootstrap_token_in_serialized_output() {
        let member_ref = MemberRef::BackendPeer {
            peer_id: "peer-123".to_string(),
            address: "https://backend.example/peers/peer-123".to_string(),
            pubkey: [9u8; 32],
            bootstrap_token: Some("secret-bootstrap-proof".into()),
            session_id: None,
        };

        let value = serde_json::to_value(&member_ref).unwrap();
        assert_eq!(value["kind"], "backend_peer");
        assert_eq!(value["peer_id"], "peer-123");
        assert_eq!(value["address"], "https://backend.example/peers/peer-123");
        assert!(
            value.get("bootstrap_token").is_none(),
            "bootstrap proof must not be exposed through serialized member refs"
        );
    }

    #[test]
    fn test_stored_v9_mob_event_roundtrip_preserves_all_spawn_replay_metadata() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let placed_spawn_id = crate::ids::PlacedSpawnId::new();
        let identity = AgentIdentity::from("researcher");
        let pubkey = [7; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "test-mob/worker/researcher",
            peer_id.to_string(),
            pubkey,
            "inproc://test-mob/worker/researcher",
        )
        .expect("member peer endpoint");
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    AgentRuntimeId::initial(identity),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_placed_spawn_id(Some(placed_spawn_id.clone()))
                .with_member_peer_endpoint(Some(endpoint.clone())),
            ),
        };

        let encoded = encode_stored_mob_event(&event).unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(stored["schema_version"], 9);
        assert!(stored["event"]["kind"].get("bridge_member_ref").is_some());
        assert!(stored["event"]["kind"].get("placed_spawn_id").is_some());
        assert!(
            String::from_utf8_lossy(&encoded).contains("member_peer_endpoint"),
            "stored spawn event must carry the replay-only endpoint"
        );
        let decoded = decode_stored_mob_event(&encoded).unwrap();

        match decoded.kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                assert_eq!(
                    member_spawned
                        .bridge_member_ref()
                        .and_then(MemberRef::bridge_session_id),
                    Some(&sid)
                );
                assert_eq!(member_spawned.placed_spawn_id(), Some(&placed_spawn_id));
                assert_eq!(member_spawned.member_peer_endpoint(), Some(&endpoint));
            }
            other => panic!("expected MemberSpawned, got {other:?}"),
        }
    }

    #[test]
    fn test_stored_member_spawned_roundtrip_preserves_the_owed_kickoff_prompt() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("rotated");
        let prompt = meerkat_core::types::ContentInput::from("start the owed work");
        let mut event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    AgentRuntimeId::new(identity, Generation::new(1)),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
                .with_kickoff_prompt(Some(prompt.clone())),
            ),
        };

        event
            .kind
            .member_spawned_mut()
            .expect("member row")
            .runtime_mode = MobRuntimeMode::TurnDriven;
        let public = serde_json::to_value(&event).expect("public event payload");
        assert!(
            public["kind"].get("kickoff_prompt").is_none(),
            "the public event never carries the kickoff prompt"
        );
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(stored["schema_version"], 9);
        assert!(stored["event"]["kind"].get("kickoff_prompt").is_some());
        match decode_stored_mob_event(&encoded).expect("decode").kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                assert_eq!(member_spawned.kickoff_prompt(), Some(&prompt));
            }
            other => panic!("expected MemberSpawned, got {other:?}"),
        }

        assert!(
            stored["event"]["kind"]
                .get("kickoff_as_initial_turn")
                .is_none()
        );
        let direct = decode_stored_mob_event(&encoded).expect("decode a record without the marker");
        assert!(
            matches!(direct.kind.member_spawned().and_then(|member| member.kickoff_prompt.as_ref()),
            Some(RecordedKickoffPrompt::Direct(content)) if content == &prompt)
        );

        let mut initial_turn = event.clone();
        let spawned = initial_turn.kind.member_spawned_mut().expect("member row");
        spawned.kickoff_prompt = Some(RecordedKickoffPrompt::InitialTurn(prompt.clone()));
        let hidden = serde_json::to_value(&initial_turn).expect("public event");
        assert_eq!(
            hidden, public,
            "the admission mode is private journal material"
        );
        let bytes = encode_stored_mob_event(&initial_turn).expect("encode spawned initial turn");
        let image: serde_json::Value = serde_json::from_slice(&bytes).expect("stored event");
        assert_eq!(image["event"]["kind"]["kickoff_as_initial_turn"], true);
        assert_eq!(
            image["event"]["kind"]["kickoff_prompt"],
            stored["event"]["kind"]["kickoff_prompt"]
        );
        let decoded = decode_stored_mob_event(&bytes).expect("restore admission mode");
        assert!(matches!(
            decoded.kind.member_spawned().and_then(|member| member.kickoff_prompt.as_ref()),
            Some(RecordedKickoffPrompt::InitialTurn(content)) if content == &prompt
        ));

        assert_eq!(image["schema_version"], INITIAL_TURN_MEMBERSHIP_VERSION);
        let invalid = |v: &serde_json::Value| {
            let bytes = serde_json::to_vec(v).expect("encode fixture");
            assert!(decode_stored_journal_row(&bytes).is_err());
        };
        let mut no_prompt = image.clone();
        no_prompt["event"]["kind"]
            .as_object_mut()
            .unwrap()
            .remove("kickoff_prompt");
        invalid(&no_prompt);
        let mut wrong_mode = image.clone();
        wrong_mode["event"]["kind"]["runtime_mode"] =
            serde_json::to_value(MobRuntimeMode::AutonomousHost).unwrap();
        invalid(&wrong_mode);
        let mut wrong_version = image.clone();
        wrong_version["schema_version"] = CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION.into();
        invalid(&wrong_version);
        let mut no_marker = image.clone();
        no_marker["event"]["kind"]
            .as_object_mut()
            .unwrap()
            .remove("kickoff_as_initial_turn");
        invalid(&no_marker);

        // A journal written before the field decodes it as absent.
        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove("kickoff_prompt"));
        assert!(removed.is_some());
        let legacy = serde_json::to_vec(&stored).expect("encode without the prompt");
        match decode_stored_mob_event(&legacy).expect("decode").kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                assert_eq!(member_spawned.kickoff_prompt(), None);
            }
            other => panic!("expected MemberSpawned, got {other:?}"),
        }
    }

    /// The unborn seat marker on a seat's row and the born marker on the
    /// first wake's binding row are internal: stored by the event codec only,
    /// absent from the public event, and decoded as `false` from a journal
    /// written before them.
    #[test]
    fn test_stored_seat_session_markers_roundtrip_and_stay_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("seated");
        let runtime_id = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let seat = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    runtime_id.clone(),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_seat_session_unborn(true),
            ),
        };
        let born = MobEvent {
            cursor: 2,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSessionBindingRecovered(
                MemberSessionBindingRecoveredEvent::seat_session_born(identity, runtime_id, sid),
            ),
        };
        for (event, marker) in [(&seat, "seat_session_unborn"), (&born, "seat_session_born")] {
            let public = serde_json::to_value(event).expect("public event payload");
            assert!(
                public["kind"].get(marker).is_none(),
                "the public event never carries {marker}"
            );
            let encoded = encode_stored_mob_event(event).expect("encode");
            let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
            assert_eq!(
                stored["event"]["kind"][marker],
                serde_json::Value::Bool(true)
            );
            let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
            assert!(
                marker_set(&decoded),
                "{marker} survives the stored roundtrip"
            );
            let removed = stored
                .get_mut("event")
                .and_then(|event| event.get_mut("kind"))
                .and_then(serde_json::Value::as_object_mut)
                .and_then(|kind| kind.remove(marker));
            assert!(removed.is_some());
            let legacy = serde_json::to_vec(&stored).expect("encode without the marker");
            let decoded = decode_stored_mob_event(&legacy).expect("decode").kind;
            assert!(
                !marker_set(&decoded),
                "a journal written before {marker} decodes it as false"
            );
        }

        fn marker_set(kind: &MobEventKind) -> bool {
            match kind {
                MobEventKind::MemberSpawned(spawned) => spawned.seat_session_unborn(),
                MobEventKind::MemberSessionBindingRecovered(recovered) => {
                    recovered.records_seat_session_born()
                }
                other => panic!("unexpected kind {other:?}"),
            }
        }
    }

    /// The dispatch admission lineage marker on a spawn row is internal:
    /// stored by the event codec only, absent from the public event, and
    /// decoded as `false` from a journal written before it; roster replay
    /// reads it back onto the member's entry.
    #[test]
    fn test_stored_dispatch_admission_lineage_roundtrips_and_stays_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("gated-fork-child");
        let runtime_id = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let spawned = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    runtime_id,
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
                .with_dispatch_admission_lineage(true),
            ),
        };
        let marker = "dispatch_admission_lineage";
        let public = serde_json::to_value(&spawned).expect("public event payload");
        assert!(
            public["kind"].get(marker).is_none(),
            "the public event never carries {marker}"
        );
        let encoded = encode_stored_mob_event(&spawned).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"][marker],
            serde_json::Value::Bool(true)
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        assert!(
            lineage_set(&decoded.kind),
            "{marker} survives the stored roundtrip"
        );
        let roster = crate::roster::Roster::project(std::slice::from_ref(&decoded));
        assert!(
            roster
                .get(&identity)
                .expect("the replayed member")
                .dispatch_admission_lineage,
            "roster replay keeps the member's lineage"
        );
        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove(marker));
        assert!(removed.is_some());
        let legacy = serde_json::to_vec(&stored).expect("encode without the marker");
        let decoded = decode_stored_mob_event(&legacy).expect("decode");
        assert!(
            !lineage_set(&decoded.kind),
            "a journal written before {marker} decodes it as false"
        );

        fn lineage_set(kind: &MobEventKind) -> bool {
            match kind {
                MobEventKind::MemberSpawned(spawned) => spawned.dispatch_admission_lineage(),
                other => panic!("unexpected kind {other:?}"),
            }
        }
    }

    /// The host's choice for a member's kickoff notices is internal to the
    /// spawn row: stored by the event codec only, and only when it is not
    /// the default; absent from the public event; decoded as the default
    /// from a journal written before it and from a value this build does
    /// not know. Roster replay reads it for the member's incarnation, and a
    /// later seat row of the member that carries none replaces it. The key
    /// changes no schema version, so a reader that predates it reads the
    /// row as an ordinary member row.
    #[test]
    fn test_stored_kickoff_notices_roundtrip_and_stay_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("quiet-helper");
        let spawned = |generation: u64, kickoff_notices: crate::KickoffNotices| MobEvent {
            cursor: generation,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(generation),
                    FenceToken::new(generation + 1),
                    AgentRuntimeId::new(identity.clone(), Generation::new(generation)),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_kickoff_notices(kickoff_notices),
            ),
        };
        let key = "kickoff_notices";
        let quiet = spawned(1, crate::KickoffNotices::Off);
        let public = serde_json::to_value(&quiet).expect("public event payload");
        assert!(
            public["kind"].get(key).is_none(),
            "the public event never carries {key}"
        );

        let encoded = encode_stored_mob_event(&quiet).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(stored["event"]["kind"][key], serde_json::json!("off"));
        // The same row with the default: the same event, the choice put back.
        let mut plain = quiet.clone();
        if let MobEventKind::MemberSpawned(spawned) = &mut plain.kind {
            spawned.kickoff_notices = crate::KickoffNotices::WiredPeers;
        }
        let plain_stored: serde_json::Value =
            serde_json::from_slice(&encode_stored_mob_event(&plain).expect("encode"))
                .expect("parse");
        assert!(
            plain_stored["event"]["kind"].get(key).is_none(),
            "the default is not written"
        );
        assert_eq!(
            stored["schema_version"], plain_stored["schema_version"],
            "the key changes no schema version"
        );
        let mut without_the_key = stored.clone();
        without_the_key["event"]["kind"]
            .as_object_mut()
            .expect("the stored kind")
            .remove(key);
        assert_eq!(
            without_the_key, plain_stored,
            "the stored row differs from the member's ordinary row by the one key and nothing else"
        );

        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        assert_eq!(notices(&decoded.kind), crate::KickoffNotices::Off);
        let roster = crate::roster::Roster::project(std::slice::from_ref(&decoded));
        assert_eq!(
            roster.kickoff_notices(&identity),
            crate::KickoffNotices::Off,
            "roster replay keeps the member's choice"
        );
        let reseated = spawned(2, crate::KickoffNotices::WiredPeers);
        let roster = crate::roster::Roster::project(&[decoded, reseated]);
        assert_eq!(
            roster.kickoff_notices(&identity),
            crate::KickoffNotices::WiredPeers,
            "a later seat row of the member that carries none replaces it"
        );

        stored["event"]["kind"]
            .as_object_mut()
            .expect("the stored kind")
            .remove(key);
        let legacy = serde_json::to_vec(&stored).expect("encode without the key");
        assert_eq!(
            notices(&decode_stored_mob_event(&legacy).expect("decode").kind),
            crate::KickoffNotices::WiredPeers,
            "a journal written before {key} decodes it as the default"
        );
        stored["event"]["kind"][key] = serde_json::json!("a value of a later release");
        let later = serde_json::to_vec(&stored).expect("encode a later value");
        assert_eq!(
            notices(&decode_stored_mob_event(&later).expect("decode").kind),
            crate::KickoffNotices::WiredPeers,
            "a value this build cannot read is the default: the notices are sent"
        );

        fn notices(kind: &MobEventKind) -> crate::KickoffNotices {
            match kind {
                MobEventKind::MemberSpawned(spawned) => spawned.kickoff_notices(),
                other => panic!("unexpected kind {other:?}"),
            }
        }
    }

    /// The fork lineage root of a fork-derived member, for operator
    /// instructions, is stored by the event codec only, absent from the
    /// public event and from the stored row of a member that is not
    /// fork-derived, and decoded as none from a journal written before it.
    #[test]
    fn test_stored_instruction_lineage_root_roundtrips_and_stays_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("fork-child");
        let root = AgentIdentity::from("first-member");
        let row = |root: Option<AgentIdentity>| MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    AgentRuntimeId::new(identity.clone(), Generation::new(1)),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_instruction_lineage_root(root),
            ),
        };
        let marker = "instruction_lineage_root";
        let spawned = row(Some(root.clone()));
        let public = serde_json::to_value(&spawned).expect("public event payload");
        assert!(
            public["kind"].get(marker).is_none(),
            "the public event never carries {marker}"
        );
        let encoded = encode_stored_mob_event(&spawned).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"][marker],
            serde_json::Value::String("first-member".to_string())
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        assert_eq!(
            root_of(&decoded.kind),
            Some(root),
            "{marker} survives the stored roundtrip"
        );

        let plain = encode_stored_mob_event(&row(None)).expect("encode");
        let plain: serde_json::Value = serde_json::from_slice(&plain).expect("parse");
        assert!(
            plain["event"]["kind"].get(marker).is_none(),
            "the row of a member that is not fork-derived stores no {marker}"
        );

        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove(marker));
        assert!(removed.is_some());
        let legacy = serde_json::to_vec(&stored).expect("encode without the root");
        let decoded = decode_stored_mob_event(&legacy).expect("decode");
        assert_eq!(
            root_of(&decoded.kind),
            None,
            "a journal written before {marker} decodes it as none"
        );

        fn root_of(kind: &MobEventKind) -> Option<AgentIdentity> {
            match kind {
                MobEventKind::MemberSpawned(spawned) => spawned.instruction_lineage_root().cloned(),
                other => panic!("unexpected kind {other:?}"),
            }
        }
    }

    /// The seat record of a member is stored by the event codec only: absent
    /// from the public event and from a row that holds none, ignored by a
    /// reader of the public form, decoded as none from a journal written
    /// before it, and written back as stored when it holds members this
    /// build does not know. The stored schema does not move.
    #[test]
    fn test_stored_seat_lineage_roundtrips_and_stays_internal() {
        use crate::runtime::StoredSeatLineage;
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("seated");
        let record: StoredSeatLineage = serde_json::from_value(serde_json::json!({
            "recorded_by": "shell",
            "kind": "unproven",
        }))
        .expect("a stored record");
        let row = |seat: Option<StoredSeatLineage>| MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    AgentRuntimeId::new(identity.clone(), Generation::new(1)),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_seat_lineage(seat),
            ),
        };
        let marker = "seat_lineage";
        assert_eq!(CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION, 9);
        let spawned = row(Some(record.clone()));
        let mut public = serde_json::to_value(&spawned).expect("public event payload");
        assert!(
            public["kind"].get(marker).is_none(),
            "the public event never carries {marker}"
        );
        let encoded = encode_stored_mob_event(&spawned).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"][marker],
            serde_json::json!({ "recorded_by": "shell", "kind": "unproven" })
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        assert_eq!(
            seat_of(&decoded.kind),
            Some(record),
            "{marker} survives the stored roundtrip"
        );

        // A reader of the public form ignores the member.
        public["kind"][marker] = stored["event"]["kind"][marker].clone();
        let read: MobEvent = serde_json::from_value(public).expect("the public form reads it");
        assert_eq!(seat_of(&read.kind), None);

        // Members a later release wrote are written back as stored.
        stored["event"]["kind"][marker]["kind"] = "a_later_kind".into();
        stored["event"]["kind"][marker]["a_later_member"] = serde_json::json!({ "kept": true });
        let later = serde_json::to_vec(&stored).expect("encode a later row");
        let decoded = decode_stored_mob_event(&later).expect("decode");
        let again = encode_stored_mob_event(&decoded).expect("encode");
        let again: serde_json::Value = serde_json::from_slice(&again).expect("parse");
        assert_eq!(
            again["event"]["kind"][marker], stored["event"]["kind"][marker],
            "a later release's {marker} is written back unchanged"
        );

        let plain = encode_stored_mob_event(&row(None)).expect("encode");
        let plain: serde_json::Value = serde_json::from_slice(&plain).expect("parse");
        assert!(
            plain["event"]["kind"].get(marker).is_none(),
            "a row that holds no record stores no {marker}"
        );

        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove(marker));
        assert!(removed.is_some());
        let legacy = serde_json::to_vec(&stored).expect("encode without the record");
        let decoded = decode_stored_mob_event(&legacy).expect("decode");
        assert_eq!(
            seat_of(&decoded.kind),
            None,
            "a journal written before {marker} decodes it as none"
        );

        fn seat_of(kind: &MobEventKind) -> Option<StoredSeatLineage> {
            match kind {
                MobEventKind::MemberSpawned(spawned) => spawned.seat_lineage().cloned(),
                other => panic!("unexpected kind {other:?}"),
            }
        }
    }

    // The v0.9.23 envelope check for the two membership rows in this
    // fixture (neither carries an initial turn). It runs before that
    // reader's open SeatBuildInputs decoder would ignore the reset.
    fn check_model_reset_envelope(event: &MobEvent, reset_path: &str) {
        let encoded = encode_stored_mob_event(event).unwrap();
        let mut stored: Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(stored["schema_version"], SELECTED_MODEL_RESET_VERSION);
        assert_ne!(
            stored["schema_version"], 9,
            "the previous reader must refuse"
        );
        assert_eq!(
            encode_stored_mob_event(&decode_stored_mob_event(&encoded).unwrap()).unwrap(),
            encoded
        );
        let mut downgraded = stored.clone();
        downgraded["schema_version"] = 9.into();
        assert!(decode_stored_mob_event(&serde_json::to_vec(&downgraded).unwrap()).is_err());
        let inputs = stored
            .pointer_mut(reset_path)
            .unwrap()
            .as_object_mut()
            .unwrap();
        assert!(inputs.remove("model_reset").is_some());
        assert!(decode_stored_mob_event(&serde_json::to_vec(&stored).unwrap()).is_err());
    }

    fn reset_inputs(session_id: SessionId) -> crate::runtime::SeatBuildInputs {
        crate::runtime::SeatBuildInputs {
            model_reset: Some(Box::new(crate::identity::SelectedModelReset {
                session_id,
                from: ProfileName::from("lead"),
            })),
            ..Default::default()
        }
    }

    /// The build inputs an unborn seat carries to its first build survive the
    /// stored roundtrip, never reach the public event, and are absent from a
    /// row written before them.
    #[test]
    fn test_stored_seat_build_inputs_roundtrip_and_stay_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("seated");
        let inputs = crate::runtime::SeatBuildInputs {
            model_reset: None,
            context: Some(serde_json::json!({"desk": "north"})),
            additional_instructions: Some(vec!["Answer briefly.".to_string()]),
            system_prompt_override: Some(crate::runtime::SpawnSystemPromptOverride::Replace(
                "You keep the north desk.".to_string(),
            )),
            budget_limits: Some(meerkat_core::BudgetLimits {
                max_tokens: Some(4096),
                ..Default::default()
            }),
            tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::default()),
            application_tool_policy: Some(meerkat_core::ApplicationToolPolicyBinding::Inherit),
            auth_binding: None,
            web_search: meerkat_core::ToolCategoryOverride::Disable,
        };
        let seat = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    AgentRuntimeId::new(identity, Generation::new(1)),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
                .with_seat_session_unborn(true)
                .with_seat_build_inputs(Some(inputs.clone())),
            ),
        };
        let public = serde_json::to_value(&seat).expect("public event payload");
        assert!(
            public["kind"].get("seat_build_inputs").is_none(),
            "the public event never carries the seat's build inputs"
        );
        let encoded = encode_stored_mob_event(&seat).expect("encode");
        let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
        let MobEventKind::MemberSpawned(spawned) = &decoded else {
            panic!("unexpected kind {decoded:?}");
        };
        assert_eq!(spawned.seat_build_inputs(), Some(&inputs));
        let mut revival = seat.clone();
        let member = revival.kind.member_spawned_mut().unwrap();
        member.seat_session_unborn = false;
        member.resume_from_role = Some(ProfileName::from("lead"));
        member.seat_build_inputs = Some(reset_inputs(SessionId::from_uuid(Uuid::nil())));
        check_model_reset_envelope(&revival, "/event/kind/seat_build_inputs");
        assert_eq!(serde_json::to_value(&revival).unwrap(), public);

        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove("seat_build_inputs"));
        assert_eq!(stored["schema_version"], 9);
        assert!(removed.unwrap().get("model_reset").is_none());
        let legacy = serde_json::to_vec(&stored).expect("encode without the inputs");
        let decoded = decode_stored_mob_event(&legacy).expect("decode").kind;
        let MobEventKind::MemberSpawned(spawned) = &decoded else {
            panic!("unexpected kind {decoded:?}");
        };
        assert_eq!(
            spawned.seat_build_inputs(),
            None,
            "a row written before the inputs decodes them as absent"
        );
    }

    /// A seat's context is a free value from outside (a spawn's context, a
    /// roster row's). The stored row keeps it four levels deeper than it
    /// nests alone: the row, the event, its kind and the seat's build
    /// inputs. A context nested to the bound of `meerkat_core`'s entry
    /// check, and eight levels more, survives the stored roundtrip; and the
    /// deepest context that does is pinned, so that a new wrapper around it
    /// shows here.
    #[test]
    fn a_stored_seat_context_nested_to_the_bound_reads_back() {
        /// The deepest nesting the JSON layer reads.
        const READ_BY_THE_JSON_LAYER: usize = 127;
        /// The levels the stored row adds around a seat's context.
        const LEVELS_AROUND_THE_CONTEXT: usize = 4;
        /// The room that must stay under what the JSON layer reads.
        const ROOM: usize = 8;

        // A context whose arrays and objects nest `depth` deep.
        fn nested(depth: usize) -> serde_json::Value {
            let mut value = serde_json::json!(1);
            for _ in 1..depth {
                value = serde_json::Value::Array(vec![value]);
            }
            serde_json::json!({ "rows": value })
        }

        // Whether a seat whose context nests `depth` deep is stored and
        // read back as it was.
        fn reads_back(depth: usize) -> bool {
            let sid = SessionId::from_uuid(Uuid::nil());
            let identity = AgentIdentity::from("seated");
            let inputs = crate::runtime::SeatBuildInputs {
                context: Some(nested(depth)),
                ..Default::default()
            };
            let seat = MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: MobId::from("test-mob"),
                kind: MobEventKind::MemberSpawned(
                    MemberSpawnedEvent::new(
                        identity.clone(),
                        Generation::new(1),
                        FenceToken::new(2),
                        AgentRuntimeId::new(identity, Generation::new(1)),
                        ProfileName::from("worker"),
                    )
                    .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
                    .with_seat_session_unborn(true)
                    .with_seat_build_inputs(Some(inputs.clone())),
                ),
            };
            let Ok(encoded) = encode_stored_mob_event(&seat) else {
                return false;
            };
            match decode_stored_mob_event(&encoded) {
                Ok(decoded) => matches!(
                    &decoded.kind,
                    MobEventKind::MemberSpawned(spawned)
                        if spawned.seat_build_inputs() == Some(&inputs)
                ),
                Err(_) => false,
            }
        }

        let bound = meerkat_core::MAX_JSON_NESTING;
        for depth in [bound, bound + ROOM] {
            assert!(
                reads_back(depth),
                "a seat's context nested {depth} deep is stored and reads back"
            );
        }
        let deepest = (bound..=READ_BY_THE_JSON_LAYER + 1)
            .rev()
            .find(|depth| reads_back(*depth))
            .expect("a depth reads back");
        assert_eq!(
            READ_BY_THE_JSON_LAYER - deepest,
            LEVELS_AROUND_THE_CONTEXT,
            "the deepest context that reads back nests {deepest} deep"
        );
        assert!(
            bound + LEVELS_AROUND_THE_CONTEXT + ROOM <= READ_BY_THE_JSON_LAYER,
            "the bound leaves room"
        );
    }

    /// The identity entry origin of an entry's member rides on its
    /// MemberSpawned row and on a legacy adoption's binding row, stored by
    /// the internal codec only: the public payload never carries it, the
    /// stored row round-trips it, a row without it decodes as no entry, and
    /// an origin token this build does not know decodes as no known origin.
    #[test]
    fn stored_identity_entry_roundtrips_on_its_rows_and_stays_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("declared-identity");
        let runtime_id = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let declared = crate::runtime::IdentityEntryOrigin::Declared;
        let rows = [
            MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    runtime_id.clone(),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_identity_entry(Some(declared)),
            ),
            MobEventKind::MemberSessionBindingRecovered(
                MemberSessionBindingRecoveredEvent::identity_entry_adopted(
                    identity.clone(),
                    runtime_id.clone(),
                    sid.clone(),
                    None,
                    declared,
                ),
            ),
        ];
        for kind in rows {
            let event = MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: MobId::from("test-mob"),
                kind,
            };
            let public = serde_json::to_value(&event).expect("public event payload");
            assert!(
                public["kind"].get("identity_entry").is_none(),
                "the public event never carries the entry's origin"
            );
            let encoded = encode_stored_mob_event(&event).expect("encode");
            let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
            assert_eq!(
                stored["event"]["kind"]["identity_entry"],
                serde_json::json!("declared"),
                "the stored row carries the entry's origin"
            );
            let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
            let origin = match &decoded {
                MobEventKind::MemberSpawned(spawned) => spawned.identity_entry(),
                MobEventKind::MemberSessionBindingRecovered(recovered) => {
                    assert_eq!(recovered.bridge_session_id(), Some(&sid));
                    recovered.identity_entry()
                }
                other => panic!("unexpected kind {other:?}"),
            };
            assert_eq!(origin, Some(declared));

            // A reader that predates the field keeps it in the payload it
            // parses: the public payload type ignores it, so the row reads
            // as an ordinary member row there.
            let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
                .expect("a payload with the unknown key still parses");
            assert_eq!(older_reader.cursor, 1);

            for (replacement, label) in [
                (None, "a row written before the field"),
                (
                    Some(serde_json::json!("a_later_origin")),
                    "an origin a later release wrote",
                ),
            ] {
                let mut variant = stored.clone();
                let kind = variant
                    .get_mut("event")
                    .and_then(|event| event.get_mut("kind"))
                    .and_then(serde_json::Value::as_object_mut)
                    .expect("stored kind object");
                kind.remove("identity_entry");
                if let Some(token) = replacement {
                    kind.insert("identity_entry".to_string(), token);
                }
                let bytes = serde_json::to_vec(&variant).expect("encode variant");
                let decoded = decode_stored_mob_event(&bytes)
                    .expect("decode variant")
                    .kind;
                let origin = match &decoded {
                    MobEventKind::MemberSpawned(spawned) => spawned.identity_entry(),
                    MobEventKind::MemberSessionBindingRecovered(recovered) => {
                        recovered.identity_entry()
                    }
                    other => panic!("unexpected kind {other:?}"),
                };
                assert_eq!(origin, None, "{label} decodes as no entry");
            }
        }
    }

    /// A created entry's origin round-trips through its stored token, and an
    /// origin token this build does not know is kept as stored: the row
    /// decodes with no known origin and the token kept (its replay reserves
    /// the name as unreadable), and an encode writes the token back
    /// unchanged.
    #[test]
    fn an_unknown_stored_origin_token_is_kept_and_a_created_origin_round_trips() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("created-identity");
        let runtime_id = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let created = crate::runtime::IdentityEntryOrigin::Created;
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(1),
                    FenceToken::new(2),
                    runtime_id,
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
                .with_identity_entry(Some(created)),
            ),
        };
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"]["identity_entry"],
            serde_json::json!("created")
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        let MobEventKind::MemberSpawned(spawned) = &decoded.kind else {
            panic!("a spawn row: {decoded:?}");
        };
        assert_eq!(spawned.identity_entry(), Some(created));
        assert_eq!(spawned.unknown_identity_entry(), None);

        let mut later = stored.clone();
        later["event"]["kind"]["identity_entry"] = serde_json::json!("a_later_origin");
        let bytes = serde_json::to_vec(&later).expect("encode the later row");
        let decoded = decode_stored_mob_event(&bytes).expect("decode the later row");
        let MobEventKind::MemberSpawned(spawned) = &decoded.kind else {
            panic!("a spawn row: {decoded:?}");
        };
        assert_eq!(spawned.identity_entry(), None);
        assert_eq!(spawned.unknown_identity_entry(), Some("a_later_origin"));
        let again: serde_json::Value = serde_json::from_slice(
            &encode_stored_mob_event(&decoded).expect("encode the decoded row"),
        )
        .expect("parse");
        assert_eq!(
            again["event"]["kind"]["identity_entry"],
            serde_json::json!("a_later_origin"),
            "the token is written back as stored"
        );
    }

    /// The rotation a retirement carries out rides its start row as an
    /// internal field: the stored row carries it, the public payload never
    /// does, a reader that predates it parses the row, and a row without it
    /// or with a record this build cannot read decodes as a plain start.
    #[test]
    fn stored_rotation_record_roundtrips_on_the_retirement_start_and_stays_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("rotating-identity");
        let runtime_id = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let record = crate::runtime::MemberRotationRecord {
            target: crate::runtime::RotationTarget::SameSession,
            session_id: sid.clone(),
            peer_endpoint: None,
            successor: crate::runtime::RotationSuccessor {
                generation: Generation::new(2),
                profile: ProfileName::from("worker"),
                runtime_mode: MobRuntimeMode::TurnDriven,
                labels: BTreeMap::from([("team".to_string(), "blue".to_string())]),
                continuity_intent: crate::runtime::SpawnContinuityIntent::DurableIdentity {
                    continuity_key: identity.as_str().to_string(),
                },
                effective_profile_override: None,
                effective_model_override: None,
                definition_wiring: crate::DefinitionWiring::Applies,
                kickoff_notices: crate::KickoffNotices::WiredPeers,
                kickoff_prompt: Some("pick up where you left off".into()),
                objective_id: None,
                seat_build_inputs: None,
                spawned_by: Some(AgentIdentity::from("spawner")),
                resume_from_role: Some(ProfileName::from("lead")),
            },
        };
        let mut kind = MobEventKind::MemberRetirementStarted {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime_id,
            generation: Generation::new(1),
            role: ProfileName::from("worker"),
            releasing: None,
            session_id: Some(sid.clone()),
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        kind.set_retirement_rotation(record.clone())
            .expect("a retirement start carries a rotation");
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind,
        };
        let public = serde_json::to_value(&event).expect("public event payload");
        assert!(
            public["kind"].get("rotation").is_none(),
            "the public event never carries the rotation"
        );
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"]["rotation"]["target"],
            serde_json::json!("same_session"),
            "the stored row carries the rotation"
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
        assert_eq!(decoded.retirement_rotation(), Some(&record));
        assert_eq!(stored["schema_version"], 9);
        let mut migrating = event.clone();
        let mut handoff = record.clone();
        handoff.successor.seat_build_inputs = Some(reset_inputs(sid.clone()));
        migrating.kind.set_retirement_rotation(handoff).unwrap();
        check_model_reset_envelope(
            &migrating,
            "/event/kind/rotation/successor/seat_build_inputs",
        );
        assert_eq!(serde_json::to_value(&migrating).unwrap(), public);

        // The member's recorded kickoff notices ride the record's successor
        // only when they are not the default; a record written before the
        // key reads as the default, and a record that carries it is read
        // and written back with it.
        assert!(
            stored["event"]["kind"]["rotation"]["successor"]
                .get("kickoff_notices")
                .is_none(),
            "the default kickoff notices are not written"
        );
        let mut quiet = stored.clone();
        quiet["event"]["kind"]["rotation"]["successor"]["kickoff_notices"] =
            serde_json::json!("off");
        let quiet = decode_stored_mob_event(&serde_json::to_vec(&quiet).expect("encode"))
            .expect("a record with the key decodes");
        assert_eq!(
            quiet
                .kind
                .retirement_rotation()
                .map(|record| record.successor.kickoff_notices),
            Some(crate::KickoffNotices::Off)
        );
        let rewritten: serde_json::Value =
            serde_json::from_slice(&encode_stored_mob_event(&quiet).expect("encode"))
                .expect("parse");
        assert_eq!(
            rewritten["event"]["kind"]["rotation"]["successor"]["kickoff_notices"],
            serde_json::json!("off")
        );

        // A reader that predates the field parses the row and ignores it.
        let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
            .expect("a payload with the unknown key still parses");
        assert_eq!(older_reader.cursor, 1);

        // A row written before the field decodes as a plain retirement
        // start; a record this build cannot read fails the decode, typed,
        // instead of replaying as one.
        let variant = |replacement: Option<serde_json::Value>| {
            let mut variant = stored.clone();
            let kind = variant
                .get_mut("event")
                .and_then(|event| event.get_mut("kind"))
                .and_then(serde_json::Value::as_object_mut)
                .expect("stored kind object");
            kind.remove("rotation");
            if let Some(record) = replacement {
                kind.insert("rotation".to_string(), record);
            }
            serde_json::to_vec(&variant).expect("encode variant")
        };
        let without = decode_stored_mob_event(&variant(None))
            .expect("a row written before the field decodes")
            .kind;
        assert!(without.retirement_rotation().is_none());
        assert!(
            decode_stored_mob_event(&variant(Some(
                serde_json::json!({ "target": "a_later_target" })
            )))
            .is_err(),
            "an unreadable record fails the decode"
        );
    }

    /// The declared apply's internal fields ride their rows: the cause a
    /// retirement start records (the seal unlisted the identity) and the
    /// notice a seat on a fresh session records (the identity's archived
    /// session was gone from the store). The stored rows carry them, the
    /// public payloads never do, a reader that predates them parses the rows
    /// and ignores them, and a cause this build does not know decodes as no
    /// cause.
    #[test]
    fn stored_retirement_cause_and_history_notice_roundtrip_and_stay_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("declared-identity");
        let mut start = MobEventKind::MemberRetirementStarted {
            agent_identity: identity.clone(),
            agent_runtime_id: AgentRuntimeId::new(identity.clone(), Generation::new(0)),
            generation: Generation::new(0),
            role: ProfileName::from("worker"),
            releasing: None,
            session_id: Some(sid.clone()),
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        start
            .set_retirement_cause(crate::runtime::MemberRetirementCause::Unlisted)
            .expect("a retirement start carries a cause");
        let notice = crate::runtime::HistoryUnavailable::new(sid);
        let spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(1),
            FenceToken::new(1),
            AgentRuntimeId::new(identity, Generation::new(1)),
            ProfileName::from("worker"),
        )
        .with_history_unavailable(Some(notice.clone()));
        let row = |kind: MobEventKind| MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind,
        };
        let mut stored_start = None;
        for (event, key) in [
            (row(start), "cause"),
            (
                row(MobEventKind::MemberSpawned(spawned)),
                "history_unavailable",
            ),
        ] {
            let public = serde_json::to_value(&event).expect("public event payload");
            assert!(
                public["kind"].get(key).is_none(),
                "the public event never carries {key}"
            );
            let encoded = encode_stored_mob_event(&event).expect("encode");
            let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
            assert!(
                stored["event"]["kind"].get(key).is_some(),
                "the stored row carries {key}"
            );
            let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
            if key == "cause" {
                assert_eq!(
                    decoded.retirement_cause(),
                    Some(crate::runtime::MemberRetirementCause::Unlisted)
                );
                stored_start = Some(stored.clone());
            } else {
                assert_eq!(
                    decoded
                        .member_spawned()
                        .and_then(MemberSpawnedEvent::history_unavailable),
                    Some(&notice)
                );
            }
            let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
                .expect("a payload with the unknown key still parses");
            assert_eq!(older_reader.cursor, 1, "{key}");
        }

        // A cause a later release wrote decodes as no cause: the retirement
        // replays as one the seal did not start.
        let mut later = stored_start.expect("the start row was stored");
        later["event"]["kind"]["cause"] = json!("a_later_cause");
        let decoded = decode_stored_mob_event(&serde_json::to_vec(&later).expect("encode"))
            .expect("a later cause decodes")
            .kind;
        assert_eq!(decoded.retirement_cause(), None);
    }

    /// Whether a retirement archived its member's session rides the
    /// terminal row as an internal field: the stored row carries it, the
    /// public payload never does, a reader that predates it parses the row,
    /// and a row without it decodes as a retirement that archived nothing.
    #[test]
    fn stored_retired_session_archived_roundtrips_and_stays_internal() {
        let identity = AgentIdentity::from("archived-identity");
        let row = |session_archived: bool| MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberRetired {
                agent_identity: identity.clone(),
                generation: Generation::new(0),
                role: ProfileName::from("worker"),
                session_archived,
                facts: MemberRetiredFacts::default(),
            },
        };
        let archived = row(true);
        let public = serde_json::to_value(&archived).expect("public event payload");
        assert!(
            public["kind"].get("session_archived").is_none(),
            "the public event never carries the field"
        );
        let encoded = encode_stored_mob_event(&archived).expect("encode");
        let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(stored["event"]["kind"]["session_archived"], json!(true));
        assert!(
            decode_stored_mob_event(&encoded)
                .expect("decode")
                .kind
                .retired_session_archived()
        );
        let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
            .expect("a payload with the unknown key still parses");
        assert!(!older_reader.kind.retired_session_archived());

        let plain = encode_stored_mob_event(&row(false)).expect("encode");
        let plain_stored: serde_json::Value = serde_json::from_slice(&plain).expect("parse");
        assert!(
            plain_stored["event"]["kind"]
                .get("session_archived")
                .is_none(),
            "a retirement that archived nothing writes no key"
        );
        assert!(
            !decode_stored_mob_event(&plain)
                .expect("decode")
                .kind
                .retired_session_archived()
        );
    }

    /// What a retirement row records for the member lifecycle journal read
    /// (its session, the identity entry it was the member of, why it ended,
    /// and the rotation whose terminal step retired it) rides the row as
    /// internal fields under keys of their own: the stored row carries them,
    /// the public payload never does, a reader that predates them parses the
    /// row, a row written before them decodes them as absent, and a cause or
    /// a rotation target this build does not know decodes as none. The stored
    /// schema version stays 9.
    ///
    /// RED (before the codec stores them): the stored row carries no
    /// `retired_session`, and its decode answers no facts.
    #[test]
    fn stored_retired_facts_roundtrip_and_stay_internal() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberRetired {
                agent_identity: AgentIdentity::from("retired-identity"),
                generation: Generation::new(0),
                role: ProfileName::from("worker"),
                session_archived: true,
                facts: MemberRetiredFacts {
                    session_id: Some(sid.clone()),
                    cause: Some(crate::runtime::MemberRetirementCause::Unlisted),
                    identity_entry: Some(crate::runtime::IdentityEntryOrigin::Declared),
                    unknown_identity_entry: None,
                    rotation: Some(crate::runtime::RetiredRotation::new(
                        crate::runtime::RotationTarget::FreshSession,
                        Generation::new(1),
                        ProfileName::from("lead"),
                    )),
                    identity_ended: true,
                    jobs_not_ended: Some(vec!["job-a".to_string(), "job-b".to_string()]),
                },
            },
        };
        let public = serde_json::to_value(&event).expect("public event payload");
        for key in [
            "facts",
            "retired_session",
            "retired_cause",
            "retired_entry",
            "retired_rotation",
            "retired_identity_ended",
            "retired_jobs_not_ended",
        ] {
            assert!(
                public["kind"].get(key).is_none(),
                "the public event never carries {key}"
            );
        }
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(stored["schema_version"], 9, "the stored schema stays 9");
        assert_eq!(
            stored["event"]["kind"]["retired_session"],
            json!(sid.to_string()),
            "the stored row carries the retired session"
        );
        assert_eq!(stored["event"]["kind"]["retired_cause"], json!("unlisted"));
        assert_eq!(stored["event"]["kind"]["retired_entry"], json!("declared"));
        assert_eq!(
            stored["event"]["kind"]["retired_rotation"],
            json!({"target": "fresh_session", "successor": 1, "successor_role": "lead"})
        );
        assert_eq!(
            stored["event"]["kind"]["retired_identity_ended"],
            json!(true),
            "the stored row carries the end of the identity"
        );
        assert_eq!(
            stored["event"]["kind"]["retired_jobs_not_ended"],
            json!(["job-a", "job-b"]),
            "the stored row names the jobs that had not ended"
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode");
        assert_eq!(
            decoded.kind, event.kind,
            "the stored row round-trips its facts"
        );
        let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
            .expect("a payload with the unknown keys still parses");
        assert_eq!(older_reader.cursor, 1);

        let decode_variant = |edit: &dyn Fn(&mut serde_json::Map<String, serde_json::Value>)| {
            let mut variant = stored.clone();
            let kind = variant
                .get_mut("event")
                .and_then(|event| event.get_mut("kind"))
                .and_then(serde_json::Value::as_object_mut)
                .expect("stored kind object");
            edit(kind);
            let bytes = serde_json::to_vec(&variant).expect("encode variant");
            match decode_stored_mob_event(&bytes)
                .expect("decode variant")
                .kind
            {
                MobEventKind::MemberRetired { facts, .. } => facts,
                other => panic!("a retirement row: {other:?}"),
            }
        };
        assert_eq!(
            decode_variant(&|kind| {
                for key in [
                    "retired_session",
                    "retired_cause",
                    "retired_entry",
                    "retired_rotation",
                    "retired_identity_ended",
                    "retired_jobs_not_ended",
                ] {
                    kind.remove(key);
                }
            }),
            MemberRetiredFacts::default(),
            "a row written before the facts decodes them as absent"
        );
        assert_eq!(
            decode_variant(&|kind| {
                kind.insert(
                    "retired_jobs_not_ended".to_string(),
                    json!(["job-a", 7, "job-b"]),
                );
            })
            .jobs_not_ended,
            None,
            "a list that cannot be read whole is not known: a part of it would read as all"
        );
        assert_eq!(
            decode_variant(&|kind| {
                kind.insert("retired_jobs_not_ended".to_string(), json!("job-a"));
            })
            .jobs_not_ended,
            None,
            "a value that is not a list is not known"
        );
        assert_eq!(
            decode_variant(&|kind| {
                kind.insert("retired_jobs_not_ended".to_string(), json!([]));
            })
            .jobs_not_ended,
            Some(Vec::new()),
            "an empty list is the read's word that none was left, not an absent fact"
        );
        assert_eq!(
            decode_variant(&|kind| {
                kind.remove("retired_jobs_not_ended");
            })
            .jobs_not_ended,
            None,
            "an absent key is not known, never 'none left'"
        );
        let none_left = MobEvent {
            kind: match event.kind.clone() {
                MobEventKind::MemberRetired {
                    agent_identity,
                    generation,
                    role,
                    session_archived,
                    facts,
                } => MobEventKind::MemberRetired {
                    agent_identity,
                    generation,
                    role,
                    session_archived,
                    facts: facts.with_jobs_not_ended(Some(Vec::new())),
                },
                other => panic!("a retirement row: {other:?}"),
            },
            ..event.clone()
        };
        let none_left_stored: serde_json::Value =
            serde_json::from_slice(&encode_stored_mob_event(&none_left).expect("encode"))
                .expect("parse");
        assert_eq!(
            none_left_stored["event"]["kind"]["retired_jobs_not_ended"],
            json!([]),
            "a read that found none left is stored as an empty list"
        );
        let later = decode_variant(&|kind| {
            kind.insert("retired_cause".to_string(), json!("a_later_cause"));
            kind.insert(
                "retired_rotation".to_string(),
                json!({"target": "a_later_target", "successor": 1, "successor_role": "lead"}),
            );
        });
        assert_eq!(
            (later.session_id, later.cause, later.rotation),
            (Some(sid), None, None),
            "a cause or a rotation target a later release wrote decodes as none"
        );
    }

    /// The identity entry a retirement row records keeps the rule of the
    /// seat rows for an origin token this build does not know: the row
    /// decodes with no known entry and the token kept, and an encode writes
    /// the token back as it was stored.
    ///
    /// RED (before the codec stores the facts): the stored row carries no
    /// `retired_entry`.
    #[test]
    fn an_unknown_stored_retired_entry_token_is_kept_and_written_back() {
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberRetired {
                agent_identity: AgentIdentity::from("created-identity"),
                generation: Generation::new(0),
                role: ProfileName::from("worker"),
                session_archived: false,
                facts: MemberRetiredFacts {
                    identity_entry: Some(crate::runtime::IdentityEntryOrigin::Created),
                    ..MemberRetiredFacts::default()
                },
            },
        };
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let mut stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"]["retired_entry"],
            json!("created"),
            "the stored row carries the entry's origin"
        );
        stored["event"]["kind"]["retired_entry"] = json!("a_later_origin");
        let bytes = serde_json::to_vec(&stored).expect("encode the later row");
        let decoded = decode_stored_mob_event(&bytes).expect("decode the later row");
        let MobEventKind::MemberRetired { facts, .. } = &decoded.kind else {
            panic!("a retirement row: {decoded:?}");
        };
        assert_eq!(facts.identity_entry, None);
        assert_eq!(
            facts.unknown_identity_entry.as_deref(),
            Some("a_later_origin")
        );
        let again: serde_json::Value = serde_json::from_slice(
            &encode_stored_mob_event(&decoded).expect("encode the decoded row"),
        )
        .expect("parse");
        assert_eq!(
            again["event"]["kind"]["retired_entry"],
            json!("a_later_origin"),
            "the token is written back as stored"
        );
    }

    /// What seated an incarnation, when a rotation did, rides its seat row
    /// as an internal field (`seat_rotation`): the stored row carries it,
    /// the public payload never does, a reader that predates it parses the
    /// row, a row written before it decodes as no rotation, and a kind or a
    /// target this build does not know decodes as none.
    ///
    /// RED (before the codec stores it): the stored row carries no
    /// `seat_rotation`.
    #[test]
    fn stored_seat_rotation_roundtrips_and_stays_internal() {
        use crate::runtime::{RotationTarget, SeatRotation};
        let identity = AgentIdentity::from("seated-identity");
        for (generation, seat_rotation, stored_form) in [
            (
                Generation::new(2),
                SeatRotation::successor(Generation::new(1), RotationTarget::SameSession),
                json!({"kind": "successor", "predecessor": 1, "target": "same_session"}),
            ),
            (
                Generation::new(4),
                SeatRotation::fresh_life_after(Generation::new(3)),
                json!({"kind": "fresh_life_after", "predecessor": 3}),
            ),
            (
                Generation::new(6),
                SeatRotation::respawn_after(Generation::new(5)),
                json!({"kind": "respawn_after", "predecessor": 5}),
            ),
        ] {
            let mut spawned = MemberSpawnedEvent::new(
                identity.clone(),
                generation,
                FenceToken::new(1),
                AgentRuntimeId::new(identity.clone(), generation),
                ProfileName::from("worker"),
            );
            spawned.seat_rotation = Some(seat_rotation.clone());
            let event = MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: MobId::from("test-mob"),
                kind: MobEventKind::MemberSpawned(spawned),
            };
            let public = serde_json::to_value(&event).expect("public event payload");
            assert!(
                public["kind"].get("seat_rotation").is_none(),
                "the public event never carries the seat rotation"
            );
            let encoded = encode_stored_mob_event(&event).expect("encode");
            let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
            assert_eq!(
                stored["event"]["kind"]["seat_rotation"], stored_form,
                "the stored row carries the seat rotation"
            );
            let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
            assert_eq!(
                decoded
                    .member_spawned()
                    .and_then(|spawned| spawned.seat_rotation.clone()),
                Some(seat_rotation)
            );
            let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
                .expect("a payload with the unknown key still parses");
            assert_eq!(older_reader.cursor, 1);
            for (replacement, label) in [
                (None, "a row written before the field"),
                (
                    Some(json!({"kind": "a_later_kind", "predecessor": 1})),
                    "a kind a later release wrote",
                ),
                (
                    Some(
                        json!({"kind": "successor", "predecessor": 1, "target": "a_later_target"}),
                    ),
                    "a target a later release wrote",
                ),
            ] {
                let mut variant = stored.clone();
                let kind = variant
                    .get_mut("event")
                    .and_then(|event| event.get_mut("kind"))
                    .and_then(serde_json::Value::as_object_mut)
                    .expect("stored kind object");
                kind.remove("seat_rotation");
                if let Some(value) = replacement {
                    kind.insert("seat_rotation".to_string(), value);
                }
                let bytes = serde_json::to_vec(&variant).expect("encode variant");
                let decoded = decode_stored_mob_event(&bytes)
                    .expect("decode variant")
                    .kind;
                assert_eq!(
                    decoded
                        .member_spawned()
                        .and_then(|spawned| spawned.seat_rotation.clone()),
                    None,
                    "{label} decodes as no rotation"
                );
            }
        }
    }

    /// The stored row of `kind`, its stored kind object rewritten by
    /// `edit`, decoded.
    fn decode_edited_row(
        kind: MobEventKind,
        edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
    ) -> Result<MobEvent, serde_json::Error> {
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind,
        };
        let mut stored: serde_json::Value =
            serde_json::from_slice(&encode_stored_mob_event(&event).expect("encode"))
                .expect("parse");
        edit(
            stored["event"]["kind"]
                .as_object_mut()
                .expect("stored kind object"),
        );
        decode_stored_mob_event(&serde_json::to_vec(&stored).expect("encode the edited row"))
    }

    /// The session a seat's journal effect named when its member ref
    /// carries none (a placed member's) rides its seat row as an internal
    /// field (`seat_session`): the stored row carries it, the public payload
    /// never does, a reader that predates it parses the row, and a row
    /// written before it decodes it as absent.
    ///
    /// RED (before the codec stores it): the stored row carries no
    /// `seat_session`.
    #[test]
    fn stored_seat_session_roundtrips_and_stays_internal() {
        let identity = AgentIdentity::from("placed-identity");
        let session = SessionId::from_uuid(Uuid::nil());
        let spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(0),
            FenceToken::new(1),
            AgentRuntimeId::new(identity, Generation::new(0)),
            ProfileName::from("worker"),
        )
        .with_seat_session(Some(session.clone()));
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(spawned),
        };
        let public = serde_json::to_value(&event).expect("public event payload");
        assert!(
            public["kind"].get("seat_session").is_none(),
            "the public event never carries the seat session"
        );
        let encoded = encode_stored_mob_event(&event).expect("encode");
        let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
        assert_eq!(
            stored["event"]["kind"]["seat_session"],
            json!(session.to_string()),
            "the stored row carries the seat session"
        );
        let decoded = decode_stored_mob_event(&encoded).expect("decode").kind;
        assert_eq!(
            decoded
                .member_spawned()
                .and_then(|spawned| spawned.seat_session.clone()),
            Some(session),
            "the stored row round-trips the seat session"
        );
        let older_reader: MobEvent = serde_json::from_value(stored["event"].clone())
            .expect("a payload with the unknown key still parses");
        assert_eq!(older_reader.cursor, 1);
        let written_before = decode_edited_row(event.kind.clone(), |kind| {
            kind.remove("seat_session");
        })
        .expect("a row written before the field decodes");
        assert_eq!(
            written_before
                .kind
                .member_spawned()
                .and_then(|spawned| spawned.seat_session.clone()),
            None,
            "a row written before the field decodes it as absent"
        );
    }

    /// A seat rotation a later release wrote in a form this build cannot
    /// read reads as no rotation, whatever its shape: the decoder reads its
    /// kind first, so a later kind that carries no `predecessor` decodes as
    /// none, and its row decodes with it. The replay reads none of it.
    ///
    /// RED (before the decoder reads the kind first): the row fails its
    /// decode (missing field `predecessor`), which fails the mob's resume.
    #[test]
    fn a_later_seat_rotation_kind_without_a_predecessor_reads_absent() {
        let identity = AgentIdentity::from("seated-identity");
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(1),
            FenceToken::new(1),
            AgentRuntimeId::new(identity, Generation::new(1)),
            ProfileName::from("worker"),
        );
        spawned.seat_rotation = Some(crate::runtime::SeatRotation::fresh_life_after(
            Generation::new(0),
        ));
        let decoded = decode_edited_row(MobEventKind::MemberSpawned(spawned), |kind| {
            kind.insert("seat_rotation".to_string(), json!({"kind": "a_later_kind"}));
        })
        .expect("a later seat rotation decodes with its row");
        assert_eq!(
            decoded
                .kind
                .member_spawned()
                .and_then(|spawned| spawned.seat_rotation.clone()),
            None,
            "a later kind reads as no rotation"
        );
    }

    /// A retirement fact a later release wrote in a form this build cannot
    /// read reads as absent, each on its own: a `retired_rotation` that is
    /// not an object, a `retired_cause` and a `retired_entry` that are not
    /// strings leave the row's decode and its other facts (its session)
    /// intact. The replay reads none of them.
    ///
    /// RED (before an undecodable fact reads as absent): the row fails its
    /// decode (invalid type), which fails the mob's resume.
    #[test]
    fn a_non_object_retired_rotation_reads_absent() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let kind = MobEventKind::MemberRetired {
            agent_identity: AgentIdentity::from("retired-identity"),
            generation: Generation::new(0),
            role: ProfileName::from("worker"),
            session_archived: false,
            facts: MemberRetiredFacts {
                session_id: Some(sid.clone()),
                ..MemberRetiredFacts::default()
            },
        };
        let decoded = decode_edited_row(kind, |kind| {
            kind.insert("retired_rotation".to_string(), json!("a_later_rotation"));
            kind.insert("retired_cause".to_string(), json!(7));
            kind.insert("retired_entry".to_string(), json!(["a_later_origin"]));
        })
        .expect("a row with later facts decodes");
        let MobEventKind::MemberRetired { facts, .. } = &decoded.kind else {
            panic!("a retirement row: {decoded:?}");
        };
        assert_eq!(
            facts,
            &MemberRetiredFacts {
                session_id: Some(sid),
                ..MemberRetiredFacts::default()
            },
            "each fact this build cannot read reads as absent, and the session stays"
        );
    }

    /// Every rotation target round-trips through both stored rotations, the
    /// seat's (`seat_rotation`) and the retirement's (`retired_rotation`),
    /// under its serde form, the token a retirement start's rotation record
    /// stores too: a target this build writes, it reads back. A new
    /// `RotationTarget` variant joins the list (the match below is
    /// exhaustive in this crate).
    #[test]
    fn every_rotation_target_round_trips_in_the_stored_rotations() {
        use crate::runtime::{RetiredRotation, RotationTarget, SeatRotation};
        let identity = AgentIdentity::from("rotated-identity");
        for target in [RotationTarget::FreshSession, RotationTarget::SameSession] {
            match target {
                RotationTarget::FreshSession | RotationTarget::SameSession => {}
            }
            let token = serde_json::to_value(target).expect("the target's serde form");
            let mut spawned = MemberSpawnedEvent::new(
                identity.clone(),
                Generation::new(1),
                FenceToken::new(2),
                AgentRuntimeId::new(identity.clone(), Generation::new(1)),
                ProfileName::from("worker"),
            );
            spawned.seat_rotation = Some(SeatRotation::successor(Generation::new(0), target));
            let retired =
                RetiredRotation::new(target, Generation::new(1), ProfileName::from("lead"));
            for (kind, key) in [
                (MobEventKind::MemberSpawned(spawned), "seat_rotation"),
                (
                    MobEventKind::MemberRetired {
                        agent_identity: identity.clone(),
                        generation: Generation::new(0),
                        role: ProfileName::from("worker"),
                        session_archived: false,
                        facts: MemberRetiredFacts {
                            rotation: Some(retired.clone()),
                            ..MemberRetiredFacts::default()
                        },
                    },
                    "retired_rotation",
                ),
            ] {
                let event = MobEvent {
                    cursor: 1,
                    timestamp: Utc::now(),
                    mob_id: MobId::from("test-mob"),
                    kind,
                };
                let encoded = encode_stored_mob_event(&event).expect("encode");
                let stored: serde_json::Value = serde_json::from_slice(&encoded).expect("parse");
                assert_eq!(
                    stored["event"]["kind"][key]["target"], token,
                    "{key} stores {target:?} under its serde form"
                );
                assert_eq!(
                    decode_stored_mob_event(&encoded).expect("decode").kind,
                    event.kind,
                    "{key} round-trips {target:?}"
                );
            }
        }
    }

    #[test]
    fn test_stored_v9_member_spawned_without_peer_endpoint_decodes_to_none() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("legacy-worker");
        let pubkey = [8; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "test-mob/worker/legacy-worker",
            peer_id.to_string(),
            pubkey,
            "inproc://test-mob/worker/legacy-worker",
        )
        .expect("member peer endpoint");
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    AgentRuntimeId::initial(identity),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid.clone())))
                .with_member_peer_endpoint(Some(endpoint)),
            ),
        };

        let encoded = encode_stored_mob_event(&event).expect("encode current v9 event");
        let mut stored: serde_json::Value =
            serde_json::from_slice(&encoded).expect("parse stored event");
        let removed = stored
            .get_mut("event")
            .and_then(|event| event.get_mut("kind"))
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|kind| kind.remove("member_peer_endpoint"));
        assert!(removed.is_some(), "current event must contain the endpoint");

        let legacy_encoded = serde_json::to_vec(&stored).expect("encode v9 event without endpoint");
        let decoded = decode_stored_mob_event(&legacy_encoded)
            .expect("v9 event without endpoint must remain readable");
        match decoded.kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                assert_eq!(member_spawned.member_peer_endpoint(), None);
                assert_eq!(
                    member_spawned
                        .bridge_member_ref()
                        .and_then(MemberRef::bridge_session_id),
                    Some(&sid),
                );
            }
            other => panic!("expected MemberSpawned, got {other:?}"),
        }
    }

    #[test]
    fn test_stored_mob_event_roundtrip_preserves_recovered_member_session_binding() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("researcher");
        let pubkey = [9; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "test-mob/worker/researcher",
            peer_id.to_string(),
            pubkey,
            "inproc://test-mob/worker/researcher",
        )
        .expect("recovered member peer endpoint");
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSessionBindingRecovered(
                MemberSessionBindingRecoveredEvent::new(
                    identity.clone(),
                    AgentRuntimeId::initial(identity),
                    sid.clone(),
                )
                .with_member_peer_endpoint(Some(endpoint.clone())),
            ),
        };

        let encoded = encode_stored_mob_event(&event).unwrap();
        assert!(
            String::from_utf8_lossy(&encoded).contains("member_peer_endpoint"),
            "stored binding recovery must carry the exact recovered endpoint"
        );
        let decoded = decode_stored_mob_event(&encoded).unwrap();

        match decoded.kind {
            MobEventKind::MemberSessionBindingRecovered(recovered) => {
                assert_eq!(recovered.bridge_session_id(), Some(&sid));
                assert_eq!(recovered.member_peer_endpoint(), Some(&endpoint));
            }
            other => panic!("expected MemberSessionBindingRecovered, got {other:?}"),
        }
    }

    #[test]
    fn test_stored_v9_recovered_binding_without_peer_endpoint_decodes_to_none() {
        let sid = SessionId::from_uuid(Uuid::nil());
        let identity = AgentIdentity::from("legacy-recovered-worker");
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MemberSessionBindingRecovered(
                MemberSessionBindingRecoveredEvent::new(
                    identity.clone(),
                    AgentRuntimeId::initial(identity),
                    sid.clone(),
                ),
            ),
        };

        let encoded = encode_stored_mob_event(&event).expect("encode v9 event without endpoint");
        let decoded = decode_stored_mob_event(&encoded)
            .expect("v9 recovered binding without endpoint must remain readable");
        match decoded.kind {
            MobEventKind::MemberSessionBindingRecovered(recovered) => {
                assert_eq!(recovered.bridge_session_id(), Some(&sid));
                assert_eq!(recovered.member_peer_endpoint(), None);
            }
            other => panic!("expected MemberSessionBindingRecovered, got {other:?}"),
        }
    }

    /// DELETE_ME A6 regression: `MemberSpawned(MemberSpawnedEvent)` uses
    /// a named struct variant while every other `Member*` variant uses
    /// inline fields. The reason is load-bearing: its bridge reference and
    /// exact generation endpoint are crate-internal replay metadata gated by
    /// `#[serde(skip)]` that must never leak onto the public wire shape.
    #[test]
    fn member_spawned_public_wire_shape_excludes_internal_replay_metadata() {
        let identity = AgentIdentity::from("researcher");
        let sid = SessionId::from_uuid(Uuid::nil());
        let pubkey = [7; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "test-mob/worker/researcher",
            peer_id.to_string(),
            pubkey,
            "inproc://test-mob/worker/researcher",
        )
        .expect("member peer endpoint");
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(1),
            AgentRuntimeId::initial(identity),
            ProfileName::from("worker"),
        )
        // set the internal pointer so we know the exclusion is real,
        // not a side-effect of it being None.
        .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(sid)))
        .with_placed_spawn_id(Some(crate::ids::PlacedSpawnId::new()))
        .with_member_peer_endpoint(Some(endpoint));
        spawned.seat_rotation = Some(crate::runtime::SeatRotation::fresh_life_after(
            Generation::INITIAL,
        ));
        let seat_session = SessionId::new();
        spawned.seat_session = Some(seat_session.clone());
        let kind = MobEventKind::MemberSpawned(spawned);

        let value = serde_json::to_value(&kind).expect("serialize mob event kind");
        let object = value
            .as_object()
            .expect("MemberSpawned serializes as an object");

        // The public wire shape is {"type":"MemberSpawned", ...fields...}.
        // We don't assert the exact tag convention (that may be internally
        // tagged or adjacent); we assert the inner payload does NOT carry
        // internal replay metadata under any key path.
        let serialized = serde_json::to_string(&value).unwrap();
        assert!(
            !serialized.contains("bridge_member_ref")
                && !serialized.contains("member_peer_endpoint"),
            "public MemberSpawned wire shape must never expose internal replay metadata; got: {serialized}",
        );
        assert!(
            !serialized.contains("placed_spawn_id"),
            "public MemberSpawned wire shape must never expose placed_spawn_id; got: {serialized}",
        );
        assert!(
            !serialized.contains("seat_rotation") && !serialized.contains("fresh_life_after"),
            "public MemberSpawned wire shape must never expose the seat rotation; got: {serialized}",
        );
        assert!(
            !serialized.contains("seat_session") && !serialized.contains(&seat_session.to_string()),
            "public MemberSpawned wire shape must never expose the seat session; got: {serialized}",
        );

        // And the standard struct fields ARE present.
        let payload_carrier = object.values().find(|v| v.is_object()).unwrap_or(&value);
        let payload_object = payload_carrier.as_object().unwrap_or(object);
        assert!(
            payload_object.contains_key("agent_identity") || serialized.contains("agent_identity"),
            "public MemberSpawned must carry agent_identity: {serialized}",
        );
    }

    #[test]
    fn member_session_binding_recovered_public_wire_shape_excludes_internal_replay_metadata() {
        let identity = AgentIdentity::from("researcher");
        let sid = SessionId::from_uuid(Uuid::nil());
        let pubkey = [9; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "test-mob/worker/researcher",
            peer_id.to_string(),
            pubkey,
            "inproc://test-mob/worker/researcher",
        )
        .expect("recovered member peer endpoint");
        let kind = MobEventKind::MemberSessionBindingRecovered(
            MemberSessionBindingRecoveredEvent::new(
                identity.clone(),
                AgentRuntimeId::initial(identity),
                sid,
            )
            .with_member_peer_endpoint(Some(endpoint)),
        );

        let value = serde_json::to_value(&kind).expect("serialize mob event kind");
        let serialized = serde_json::to_string(&value).unwrap();
        assert!(
            !serialized.contains("bridge_session_id")
                && !serialized.contains("member_peer_endpoint"),
            "public MemberSessionBindingRecovered must not expose replay metadata: {serialized}",
        );
        assert!(
            serialized.contains("agent_identity"),
            "public MemberSessionBindingRecovered must carry agent_identity: {serialized}",
        );
    }

    #[test]
    fn test_decode_stored_mob_event_rejects_unversioned_payload() {
        let raw = serde_json::to_vec(&MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::MobCompleted,
        })
        .unwrap();

        let error =
            decode_stored_mob_event(&raw).expect_err("unversioned payload must be rejected");
        assert!(
            error
                .to_string()
                .contains("pre-0.6 mob event history is unsupported")
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stored_journal_metadata_checks_shape_duplicates_and_error_precedence() {
        let decode = |event: &str, version: u32| {
            let row = format!(r#"{{"event":{event},"schema_version":{version}}}"#);
            decode_stored_journal_row(row.as_bytes())
        };
        let version = CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION;
        let valid = r#""cursor":7,"mob_id":"test-mob","timestamp":"2026-02-19T00:00:00Z","kind":{"type":"mob_reset"}"#;
        for event in [
            format!(r#"{{{valid},"cursor":9}}"#),
            format!(r#"{{"cursor":false,{valid},"cursor":9}}"#),
            format!(r#"{{"future":null,{valid},"cursor":9}}"#),
        ] {
            let StoredJournalRow::Event(event) = decode(&event, version).unwrap() else {
                panic!("expected an event");
            };
            assert_eq!(event.cursor, 9);
        }
        let bad = format!(r#"{{{valid},"timestamp":false,"cursor":-1}}"#);
        let original =
            serde_json::from_value::<MobEvent>(serde_json::from_str::<Value>(&bad).unwrap())
                .unwrap_err();
        assert_eq!(
            decode(&bad, version).unwrap_err().to_string(),
            original.to_string()
        );
        let future = version + 100;
        assert_eq!(
            decode(&bad, future).unwrap_err().to_string(),
            format!("unsupported stored mob event schema_version={future}; expected {version}")
        );
        let array = r#"[7,"2026-02-19T00:00:00Z","test-mob",{"type":"mob_reset"}]"#;
        assert_eq!(
            decode(array, version).unwrap_err().to_string(),
            "stored mob event kind must be an object"
        );
        let record =
            format!(r#"{{{valid},"kind":{{"type":"mob_owner_archive_cleanup_cleared"}}}}"#);
        let StoredJournalRow::Record(record) = decode(&record, version).unwrap() else {
            panic!("expected a journal record");
        };
        assert_eq!(record.cursor, 7);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stored_journal_envelope_checks_all_fields_and_uses_the_last_duplicate() {
        let event = r#"{"cursor":1,"timestamp":"2026-02-19T00:00:00Z","mob_id":"test-mob","kind":{"type":"mob_reset"}}"#;
        let version = CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION;
        let decode = |row: String| decode_stored_journal_row(row.as_bytes());
        for row in [
            format!(
                r#"{{"event":null,"schema_version":0,"extra":{{}},"event":{event},"schema_version":{version}}}"#
            ),
            format!(r#"{{"schema_version":{version},"event":false,"ev\u0065nt":{event}}}"#),
            format!(r#"{{"extra":null,"event":{event},"schema_version":{version}}}"#),
        ] {
            assert!(matches!(decode(row), Ok(StoredJournalRow::Event(_))));
        }
        for row in [
            format!(r#"{{"event":{event},"schema_version":{version},"schema_version":0}}"#),
            format!(r#"{{"schema_version":{version},"event":{event},"event":null}}"#),
            format!("[{version},{event}]"),
        ] {
            assert!(decode(row).is_err());
        }
        for row in [
            format!(r#"{{"event":{event},"schema_version":{version},"extra":"\uD800"}}"#),
            format!(r#"{{"schema_version":{version},"event":{event}}} null"#),
        ] {
            let error = serde_json::from_str::<Value>(&row).unwrap_err();
            assert_eq!(decode(row).unwrap_err().to_string(), error.to_string());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stored_journal_row_preserves_error_precedence_and_private_field_checks() {
        let decode = |row: Value| decode_stored_journal_row(&serde_json::to_vec(&row).unwrap());
        let version = CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION;
        let future = version + 100;
        for (row, expected) in [
            (
                json!({"schema_version": future, "event": {"kind": null}}),
                format!("unsupported stored mob event schema_version={future}; expected {version}"),
            ),
            (
                json!({"schema_version": version}),
                "stored mob event missing event payload".to_string(),
            ),
            (
                json!({"schema_version": version, "event": {"kind": null}}),
                "stored mob event kind must be an object".to_string(),
            ),
            (
                json!({"schema_version": future, "event": {"kind": {
                    "type": "mob_reset", "kickoff_as_initial_turn": true,
                }}}),
                "invalid initial-turn membership marker".to_string(),
            ),
        ] {
            assert_eq!(decode(row).unwrap_err().to_string(), expected);
        }

        // Even events with no replay fields validate the two unconditional
        // private keys. Spawn-specific fields on these events are ignored.
        let mut row = json!({
            "schema_version": version,
            "event": {
                "cursor": 1,
                "timestamp": "2026-02-19T00:00:00Z",
                "mob_id": "test-mob",
                "kind": {"type": "mob_reset", "seat_session_unborn": []},
            }
        });
        assert!(matches!(
            decode(row.clone()),
            Ok(StoredJournalRow::Event(_))
        ));
        for key in ["placed_spawn_id", "bridge_member_ref"] {
            row["event"]["kind"][key] = json!(false);
            assert!(decode(row.clone()).is_err(), "accepted malformed {key}");
            row["event"]["kind"].as_object_mut().unwrap().remove(key);
        }
    }

    #[test]
    fn test_decode_stored_mob_event_rejects_unsupported_schema_version() {
        let raw = serde_json::to_vec(&json!({
            "schema_version": CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION + 1,
            "event": {
                "cursor": 1,
                "timestamp": "2026-02-19T00:00:00Z",
                "mob_id": "test-mob",
                "kind": {
                    "type": "mob_completed"
                }
            }
        }))
        .unwrap();

        let error =
            decode_stored_mob_event(&raw).expect_err("unsupported schema version must be rejected");
        assert!(
            error
                .to_string()
                .contains("unsupported stored mob event schema_version")
        );
    }

    // --- Identity-native event variant tests ---

    #[test]
    fn test_member_spawned_roundtrip() {
        let identity = AgentIdentity::from("researcher");
        roundtrip(&MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(1),
            AgentRuntimeId::initial(identity),
            ProfileName::from("worker"),
        )));
    }

    #[test]
    fn test_member_spawned_with_labels_roundtrip() {
        let identity = AgentIdentity::from("coder");
        let mut labels = BTreeMap::new();
        labels.insert("team".to_string(), "backend".to_string());
        let mut event = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(42),
            AgentRuntimeId::initial(identity),
            ProfileName::from("coder"),
        );
        event.runtime_mode = MobRuntimeMode::TurnDriven;
        event.labels = labels;
        roundtrip(&MobEventKind::MemberSpawned(event));
    }

    fn override_profile_with_mcp_servers() -> Profile {
        Profile {
            model_fallback: None,
            model: "claude-sonnet-4-5".to_string(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: ToolConfig {
                mcp_servers: vec![meerkat_core::mcp_config::McpServerConfig::stdio(
                    "planner",
                    "/bin/echo",
                    vec![],
                    std::collections::HashMap::new(),
                )],
                ..ToolConfig::default()
            },
            peer_description: "A worker".to_string(),
            external_addressable: false,
            backend: None,
            runtime_mode: MobRuntimeMode::AutonomousHost,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        }
    }

    #[test]
    fn test_member_spawned_effective_profile_override_roundtrip() {
        let identity = AgentIdentity::from("coder");
        let mut event = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(7),
            AgentRuntimeId::initial(identity),
            ProfileName::from("worker"),
        );
        event.effective_profile_override = Some(override_profile_with_mcp_servers());
        roundtrip(&MobEventKind::MemberSpawned(event));
    }

    #[test]
    fn test_member_spawned_without_override_serializes_without_the_field() {
        let identity = AgentIdentity::from("coder");
        let event = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(7),
            AgentRuntimeId::initial(identity),
            ProfileName::from("worker"),
        );
        let serialized =
            serde_json::to_string(&MobEventKind::MemberSpawned(event)).expect("serialize");
        assert!(
            !serialized.contains("effective_profile_override"),
            "None override must keep the wire shape byte-identical to pre-wave-2 events: {serialized}"
        );
    }

    #[test]
    fn test_member_spawned_pre_wave2_event_without_override_deserializes_to_none() {
        let event: MobEvent = serde_json::from_value(json!({
            "cursor": 1,
            "timestamp": "2026-02-19T00:00:00Z",
            "mob_id": "test-mob",
            "kind": {
                "type": "member_spawned",
                "agent_identity": "researcher",
                "generation": 0,
                "fence_token": 1,
                "agent_runtime_id": {
                    "identity": "researcher",
                    "generation": 0
                },
                "role": "worker",
                "runtime_mode": "autonomous_host"
            },
        }))
        .expect("pre-wave-2 stored event must stay readable");
        match event.kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                assert_eq!(member_spawned.effective_profile_override, None);
            }
            other => panic!("expected MemberSpawned, got {other:?}"),
        }
    }

    /// A fork-derived member's lineage is durable. Journals written before
    /// the field existed decode it as absent, and a non-fork keeps the old
    /// wire shape byte for byte.
    #[test]
    fn test_member_spawned_fork_source_is_durable_and_backward_compatible() {
        let legacy: MobEvent = serde_json::from_value(json!({
            "cursor": 1,
            "timestamp": "2026-02-19T00:00:00Z",
            "mob_id": "test-mob",
            "kind": {
                "type": "member_spawned",
                "agent_identity": "calendar-fork",
                "generation": 0,
                "fence_token": 1,
                "agent_runtime_id": {"identity": "calendar-fork", "generation": 0},
                "role": "worker",
                "runtime_mode": "turn_driven",
                "spawned_by": "domain-calendar"
            },
        }))
        .expect("a journal written before fork_source must stay readable");
        let MobEventKind::MemberSpawned(legacy) = legacy.kind else {
            panic!("expected MemberSpawned");
        };
        assert_eq!(legacy.fork_source, None);
        assert_eq!(
            legacy.fork_overlay,
            crate::runtime::ForkOverlayOrigin::Source
        );
        let plain =
            serde_json::to_string(&MobEventKind::MemberSpawned(legacy.clone())).expect("serialize");
        assert!(
            !plain.contains("fork_source") && !plain.contains("fork_overlay"),
            "a member that is no fork keeps the pre-existing wire shape: {plain}"
        );

        let source = meerkat_core::ForkBuildSource::new(
            meerkat_core::MobMemberBinding {
                mob_id: "test-mob".to_string(),
                role: "worker".to_string(),
                member: "domain-calendar".to_string(),
            },
            SessionId::from_uuid(Uuid::nil()),
        );
        let mut forked = legacy;
        forked.fork_source = Some(source.clone());
        let encoded =
            serde_json::to_value(MobEventKind::MemberSpawned(forked.clone())).expect("serialize");
        assert!(
            encoded.get("fork_overlay").is_none(),
            "a fork seated with its source's overlay omits the default origin: {encoded}"
        );
        assert_eq!(
            encoded["fork_source"],
            json!({
                "source_member": {
                    "mob_id": "test-mob",
                    "role": "worker",
                    "member": "domain-calendar"
                },
                "source_session_id": "00000000-0000-0000-0000-000000000000"
            })
        );
        let MobEventKind::MemberSpawned(decoded) =
            serde_json::from_value::<MobEventKind>(encoded).expect("roundtrip")
        else {
            panic!("expected MemberSpawned");
        };
        assert_eq!(decoded.fork_source, Some(source));
        assert_eq!(
            decoded.fork_overlay,
            crate::runtime::ForkOverlayOrigin::Source
        );

        // A fork seated with its fork caller's overlay records that, so a
        // restart never re-derives the source's overlay for it; a fork seated
        // with its source's own overlay records that, so a rebuild does not
        // walk above the source.
        for (origin, wire) in [
            (crate::runtime::ForkOverlayOrigin::Caller, "caller"),
            (crate::runtime::ForkOverlayOrigin::SourceOwn, "source_own"),
        ] {
            forked.fork_overlay = origin;
            let encoded = serde_json::to_value(MobEventKind::MemberSpawned(forked.clone()))
                .expect("serialize");
            assert_eq!(encoded["fork_overlay"], json!(wire));
            let MobEventKind::MemberSpawned(decoded) =
                serde_json::from_value::<MobEventKind>(encoded).expect("roundtrip")
            else {
                panic!("expected MemberSpawned");
            };
            assert_eq!(decoded.fork_overlay, origin);
        }
    }

    /// A member the definition's wiring rules apply to keeps the
    /// pre-existing wire shape (no `definition_wiring` key), so existing
    /// journals and goldens are unchanged; a journal written before the field
    /// reads `applies`; an exempt member round-trips, through the public and
    /// the stored codec.
    #[test]
    fn test_member_spawned_definition_wiring_is_durable_and_backward_compatible() {
        let legacy: MobEvent = serde_json::from_value(json!({
            "cursor": 1,
            "timestamp": "2026-02-19T00:00:00Z",
            "mob_id": "test-mob",
            "kind": {
                "type": "member_spawned",
                "agent_identity": "exempt-member",
                "generation": 0,
                "fence_token": 1,
                "agent_runtime_id": {"identity": "exempt-member", "generation": 0},
                "role": "lead",
                "runtime_mode": "turn_driven"
            },
        }))
        .expect("a journal written before definition_wiring must stay readable");
        let MobEventKind::MemberSpawned(legacy_spawned) = legacy.kind.clone() else {
            panic!("expected MemberSpawned");
        };
        assert_eq!(
            legacy_spawned.definition_wiring,
            crate::DefinitionWiring::Applies
        );
        let plain = serde_json::to_string(&MobEventKind::MemberSpawned(legacy_spawned.clone()))
            .expect("serialize");
        assert!(
            !plain.contains("definition_wiring"),
            "a member the rules apply to keeps the pre-existing wire shape: {plain}"
        );

        let mut exempt = legacy_spawned;
        exempt.definition_wiring = crate::DefinitionWiring::Exempt;
        let encoded =
            serde_json::to_value(MobEventKind::MemberSpawned(exempt.clone())).expect("serialize");
        assert_eq!(encoded["definition_wiring"], json!("exempt"));
        let MobEventKind::MemberSpawned(decoded) =
            serde_json::from_value::<MobEventKind>(encoded).expect("roundtrip")
        else {
            panic!("expected MemberSpawned");
        };
        assert_eq!(decoded.definition_wiring, crate::DefinitionWiring::Exempt);

        let stored = MobEvent {
            kind: MobEventKind::MemberSpawned(exempt),
            ..legacy
        };
        let bytes = encode_stored_mob_event(&stored).expect("encode the stored row");
        let replayed = decode_stored_mob_event(&bytes).expect("decode the stored row");
        let MobEventKind::MemberSpawned(replayed) = replayed.kind else {
            panic!("expected MemberSpawned");
        };
        assert_eq!(
            replayed.definition_wiring,
            crate::DefinitionWiring::Exempt,
            "the stored codec keeps the exemption"
        );
    }

    #[test]
    fn test_member_spawned_rejects_missing_runtime_mode() {
        let result = serde_json::from_value::<MobEvent>(json!({
            "cursor": 1,
            "timestamp": "2026-02-19T00:00:00Z",
            "mob_id": "test-mob",
            "kind": {
                "type": "member_spawned",
                "agent_identity": "researcher",
                "generation": 0,
                "fence_token": 1,
                "agent_runtime_id": {
                    "identity": "researcher",
                    "generation": 0
                },
                "role": "worker"
            },
        }));
        assert!(
            result.is_err(),
            "member_spawned without runtime_mode must be rejected"
        );
    }

    #[test]
    fn test_member_retirement_started_roundtrip() {
        let session_id = SessionId::from_uuid(Uuid::nil());
        let pubkey = [7; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let event = MobEventKind::MemberRetirementStarted {
            agent_identity: AgentIdentity::from("researcher"),
            agent_runtime_id: AgentRuntimeId::new(
                AgentIdentity::from("researcher"),
                Generation::new(2),
            ),
            generation: Generation::new(2),
            role: ProfileName::from("worker"),
            releasing: Some(session_id.clone()),
            session_id: Some(session_id),
            retiring_peer_endpoint: Some(
                TrustedPeerDescriptor::unsigned_with_pubkey(
                    "researcher",
                    peer_id.to_string(),
                    pubkey,
                    "inproc://researcher",
                )
                .expect("retiring peer endpoint"),
            ),
            preserve_machine_topology: true,
            rotation: None,
            cause: None,
        };
        let public_value = serde_json::to_value(&event).expect("serialize retirement-start event");
        let public_json = serde_json::to_string(&public_value).expect("render retirement-start");
        assert!(
            !public_json.contains("retiring_peer_endpoint")
                && !public_json.contains("preserve_machine_topology")
                && !public_json.contains(&peer_id.to_string()),
            "public retirement event must not expose the durable peer endpoint: {public_json}"
        );
        let decoded: MobEventKind =
            serde_json::from_value(public_value).expect("public retirement-start event");
        assert!(matches!(
            decoded,
            MobEventKind::MemberRetirementStarted {
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
                ..
            }
        ));

        let stored = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: event,
        };
        let encoded = encode_stored_mob_event(&stored).expect("encode stored retirement-start");
        let decoded =
            decode_stored_mob_event(&encoded).expect("decode stored retirement-start endpoint");
        assert!(matches!(
            decoded.kind,
            MobEventKind::MemberRetirementStarted {
                retiring_peer_endpoint: Some(endpoint),
                preserve_machine_topology: true,
                ..
            } if endpoint.peer_id == peer_id
        ));
    }

    #[test]
    fn test_respawn_topology_abandoned_public_wire_omits_private_correlation() {
        let identity = AgentIdentity::from("researcher");
        let generation = Generation::new(2);
        let event = MobEventKind::RespawnTopologyAbandoned {
            agent_identity: identity.clone(),
            generation,
            agent_runtime_id: Some(AgentRuntimeId::new(identity.clone(), generation)),
            fence_token: Some(FenceToken::new(41)),
        };

        let public_value = serde_json::to_value(&event).expect("serialize abandonment event");
        assert_eq!(
            public_value,
            json!({
                "type": "respawn_topology_abandoned",
                "agent_identity": "researcher",
                "generation": 2,
            }),
            "public abandonment event must expose only stable identity and generation"
        );

        let decoded: MobEventKind =
            serde_json::from_value(public_value).expect("decode public abandonment event");
        assert!(matches!(
            decoded,
            MobEventKind::RespawnTopologyAbandoned {
                agent_runtime_id: None,
                fence_token: None,
                ..
            }
        ));
    }

    #[test]
    fn test_respawn_topology_abandoned_stored_roundtrip_preserves_private_correlation() {
        let identity = AgentIdentity::from("researcher");
        let generation = Generation::new(2);
        let old_runtime_id = AgentRuntimeId::new(identity.clone(), generation);
        let old_fence_token = FenceToken::new(41);
        let stored = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::RespawnTopologyAbandoned {
                agent_identity: identity.clone(),
                generation,
                agent_runtime_id: Some(old_runtime_id.clone()),
                fence_token: Some(old_fence_token),
            },
        };

        let encoded = encode_stored_mob_event(&stored).expect("encode stored abandonment event");
        let encoded_value: serde_json::Value =
            serde_json::from_slice(&encoded).expect("decode stored abandonment JSON");
        assert_eq!(
            encoded_value["event"]["kind"]["agent_runtime_id"],
            serde_json::to_value(&old_runtime_id).expect("serialize old runtime id")
        );
        assert_eq!(encoded_value["event"]["kind"]["fence_token"], json!(41));

        let decoded =
            decode_stored_mob_event(&encoded).expect("decode stored abandonment correlation");
        assert!(matches!(
            decoded.kind,
            MobEventKind::RespawnTopologyAbandoned {
                agent_identity,
                generation: actual_generation,
                agent_runtime_id: Some(actual_runtime_id),
                fence_token: Some(actual_fence_token),
            } if agent_identity == identity
                && actual_generation == generation
                && actual_runtime_id == old_runtime_id
                && actual_fence_token == old_fence_token
        ));
    }

    #[test]
    fn test_respawn_topology_abandoned_stored_codec_requires_exact_private_correlation() {
        let identity = AgentIdentity::from("researcher");
        let generation = Generation::new(2);
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind: MobEventKind::RespawnTopologyAbandoned {
                agent_identity: identity,
                generation,
                agent_runtime_id: None,
                fence_token: None,
            },
        };

        let error = encode_stored_mob_event(&event)
            .expect_err("stored abandonment without exact private correlation must fail");
        assert!(error.to_string().contains("agent_runtime_id"));
    }

    #[test]
    fn test_remote_member_runtime_retired_roundtrip() {
        let agent_identity = AgentIdentity::from("remote-worker");
        roundtrip(&MobEventKind::RemoteMemberRuntimeRetired {
            agent_runtime_id: AgentRuntimeId::new(agent_identity.clone(), Generation::new(3)),
            agent_identity,
            fence_token: FenceToken::new(8),
            generation: Generation::new(3),
        });
    }

    #[test]
    fn test_remote_member_supervisor_revoked_roundtrip() {
        let agent_identity = AgentIdentity::from("remote-worker");
        roundtrip(&MobEventKind::RemoteMemberSupervisorRevoked {
            agent_runtime_id: AgentRuntimeId::new(agent_identity.clone(), Generation::new(3)),
            agent_identity,
            fence_token: FenceToken::new(8),
            generation: Generation::new(3),
        });
    }

    #[test]
    fn test_member_retired_roundtrip() {
        roundtrip(&MobEventKind::MemberRetired {
            agent_identity: AgentIdentity::from("researcher"),
            generation: Generation::new(2),
            role: ProfileName::from("worker"),
            session_archived: false,
            facts: MemberRetiredFacts::default(),
        });
    }

    #[test]
    fn test_member_reset_roundtrip() {
        let identity = AgentIdentity::from("worker-1");
        roundtrip(&MobEventKind::MemberReset {
            agent_identity: identity.clone(),
            previous_generation: Generation::new(0),
            new_generation: Generation::new(1),
            fence_token: FenceToken::new(2),
            agent_runtime_id: AgentRuntimeId::new(identity, Generation::new(1)),
        });
    }

    #[test]
    fn test_member_reset_generation_advancement() {
        let identity = AgentIdentity::from("agent-x");
        let event = MobEventKind::MemberReset {
            agent_identity: identity.clone(),
            previous_generation: Generation::new(3),
            new_generation: Generation::new(4),
            fence_token: FenceToken::new(99),
            agent_runtime_id: AgentRuntimeId::new(identity, Generation::new(4)),
        };
        let json = serde_json::to_string(&event).unwrap();
        let parsed: MobEventKind = serde_json::from_str(&json).unwrap();
        if let MobEventKind::MemberReset {
            previous_generation,
            new_generation,
            ..
        } = parsed
        {
            assert!(new_generation > previous_generation);
        } else {
            panic!("expected MemberReset");
        }
    }

    // --- A profile without a reasoning effort level keeps its stored shape ---

    /// The provider params of a stored profile as the release before the
    /// reasoning effort option read them: exactly these keys, any other
    /// refused.
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct BeforeProviderParams {
        #[serde(default)]
        temperature: Option<f32>,
        #[serde(default)]
        top_p: Option<f32>,
        #[serde(default)]
        max_output_tokens: Option<u32>,
        #[serde(default)]
        reasoning: Option<Value>,
        #[serde(default)]
        thinking_budget_tokens: Option<u32>,
        #[serde(default)]
        provider_tag: Option<Value>,
    }

    /// The resume override vocabulary of the release before the reasoning
    /// effort option: closed, exactly these three values.
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "snake_case")]
    enum BeforeResumeOverrideField {
        Model,
        Provider,
        ProviderParams,
    }

    /// The `provider_params` objects and `resume_overrides` arrays one
    /// serialized record holds, as that release's strict types read them.
    #[derive(Debug, Default, PartialEq)]
    struct BeforeProfileParts {
        provider_params: Vec<BeforeProviderParams>,
        resume_overrides: Vec<Vec<BeforeResumeOverrideField>>,
    }

    /// The keys the reasoning effort option brought. None of them may sit
    /// anywhere in a record whose profile names no level.
    const REASONING_EFFORT_KEYS: [&str; 4] = [
        "reasoning_effort",
        "reasoning_route_witness",
        "reasoning_effort_resolved",
        "resolved_thinking_level",
    ];

    /// Every place in `value` where an object has a reasoning effort key.
    fn reasoning_effort_key_paths(value: &Value, path: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let child_path = format!("{path}/{key}");
                    if REASONING_EFFORT_KEYS.contains(&key.as_str()) {
                        found.push(child_path.clone());
                    }
                    reasoning_effort_key_paths(child, &child_path, found);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    reasoning_effort_key_paths(item, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }

    /// Every `resume_overrides` entry in `value` that is not one of the
    /// three values the release before the option knew.
    fn resume_override_values_outside_the_old_vocabulary(
        value: &Value,
        path: &str,
        found: &mut Vec<String>,
    ) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let child_path = format!("{path}/{key}");
                    if key == "resume_overrides" {
                        match child.as_array() {
                            Some(entries) => {
                                for entry in entries {
                                    let known = entry.as_str().is_some_and(|name| {
                                        ["model", "provider", "provider_params"].contains(&name)
                                    });
                                    if !known {
                                        found.push(format!("{child_path} holds {entry}"));
                                    }
                                }
                            }
                            None => found.push(format!("{child_path} is not an array: {child}")),
                        }
                    }
                    resume_override_values_outside_the_old_vocabulary(child, &child_path, found);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    resume_override_values_outside_the_old_vocabulary(
                        item,
                        &format!("{path}/{index}"),
                        found,
                    );
                }
            }
            _ => {}
        }
    }

    /// Read every `provider_params` object and every `resume_overrides`
    /// array of `value` through the strict types of the release before the
    /// option. The first one they refuse is the error.
    fn read_profile_parts_as_before(
        value: &Value,
        path: &str,
        parts: &mut BeforeProfileParts,
    ) -> Result<(), String> {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let child_path = format!("{path}/{key}");
                    if key == "provider_params" && !child.is_null() {
                        let params: BeforeProviderParams = serde_json::from_value(child.clone())
                            .map_err(|error| format!("{child_path}: {error}"))?;
                        parts.provider_params.push(params);
                    }
                    if key == "resume_overrides" {
                        let fields: Vec<BeforeResumeOverrideField> =
                            serde_json::from_value(child.clone())
                                .map_err(|error| format!("{child_path}: {error}"))?;
                        parts.resume_overrides.push(fields);
                    }
                    read_profile_parts_as_before(child, &child_path, parts)?;
                }
                Ok(())
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    read_profile_parts_as_before(item, &format!("{path}/{index}"), parts)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// A profile whose provider params set a temperature and an output
    /// limit, and whose resume overrides are the three older values.
    fn profile_with_params_and_no_level() -> Profile {
        Profile {
            model_fallback: None,
            model: "claude-sonnet-4-5".to_string(),
            provider: Some(meerkat_core::Provider::Anthropic),
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: vec![
                crate::profile::ResumeOverrideField::Model,
                crate::profile::ResumeOverrideField::Provider,
                crate::profile::ResumeOverrideField::ProviderParams,
            ],
            skills: vec![],
            tools: ToolConfig::default(),
            peer_description: "A worker".to_string(),
            external_addressable: false,
            backend: None,
            runtime_mode: MobRuntimeMode::AutonomousHost,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: Some(
                meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                    temperature: Some(0.5),
                    max_output_tokens: Some(512),
                    ..Default::default()
                },
            ),
            durable: false,
        }
    }

    fn stored_event_value(kind: MobEventKind) -> Value {
        let event = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind,
        };
        let encoded = encode_stored_mob_event(&event).expect("a mob event encodes");
        serde_json::from_slice(&encoded).expect("a stored mob event is JSON")
    }

    /// One serialized record of a mob that embeds a profile.
    struct StoredRecord {
        name: &'static str,
        /// The record holds the whole definition: the worker profile and the
        /// plain one, which stores `provider_params: null` and an empty
        /// `resume_overrides`. Any other record holds the worker profile only.
        holds_definition: bool,
        value: Value,
    }

    /// Every stored record of a mob that embeds `worker`: the definition
    /// itself (with a second profile that has no provider params), the
    /// stored events that hold the definition, the stored spawn event of a
    /// member whose profile snapshot is `worker`, the portable profile made
    /// from it, the identity intent row that holds that portable profile and
    /// the member spec a placed spawn sends.
    fn records_that_store(worker: &Profile) -> Vec<StoredRecord> {
        use meerkat_contracts::wire::{
            PortableDefinitionExtract, PortableMemberSpec, PortableSpawnOverlay,
            PortableSystemPrompt, WireMobRuntimeMode,
        };

        let mut definition = sample_definition();
        definition.profiles.insert(
            ProfileName::from("worker"),
            ProfileBinding::Inline(Box::new(worker.clone())),
        );
        let mut plain = worker.clone();
        plain.provider_params = None;
        plain.resume_overrides = Vec::new();
        definition.profiles.insert(
            ProfileName::from("plain"),
            ProfileBinding::Inline(Box::new(plain)),
        );

        let identity = AgentIdentity::from("worker-1");
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(7),
            AgentRuntimeId::initial(identity.clone()),
            ProfileName::from("worker"),
        );
        spawned.effective_profile_override = Some(worker.clone());

        let portable = crate::portable_profile::project_portable_profile(
            worker,
            MobRuntimeMode::AutonomousHost,
            &definition.models,
            identity.as_str(),
            "worker",
            Vec::new(),
        )
        .expect("the profile has a portable form");

        let (_, identity_intent) = crate::identity::identity_adoption_fixture_with(
            MobId::from("test-mob"),
            identity.clone(),
            "adopt-1",
            SessionId::new(),
            |material| material.profile = portable.clone(),
        );

        let member_spec = PortableMemberSpec {
            mob_id: "test-mob".to_string(),
            profile_name: "worker".to_string(),
            agent_identity: identity.as_str().to_string(),
            profile: portable.clone(),
            definition_extract: PortableDefinitionExtract::default(),
            overlay: PortableSpawnOverlay {
                context: None,
                labels: None,
                additional_instructions: None,
                system_prompt: PortableSystemPrompt::Disable,
                tool_access_policy: None,
                tool_category_overrides: meerkat_core::ToolCategoryOverrides::default(),
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                mob_tool_authority_context: None,
                work_orders: false,
                auth_binding: None,
                budget_limits: None,
                runtime_mode: WireMobRuntimeMode::AutonomousHost,
                continuity_intent: Default::default(),
            },
            required_env_keys: Vec::new(),
        };

        let record = |name, holds_definition, value| StoredRecord {
            name,
            holds_definition,
            value,
        };
        vec![
            record(
                "mob definition",
                true,
                serde_json::to_value(&definition).expect("a definition serializes"),
            ),
            record(
                "stored mob-created event",
                true,
                stored_event_value(MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                }),
            ),
            record(
                "stored definition-updated event",
                true,
                stored_event_value(MobEventKind::MobDefinitionUpdated {
                    epoch: 2,
                    definition: Box::new(definition),
                }),
            ),
            record(
                "stored member-spawned event",
                false,
                stored_event_value(MobEventKind::MemberSpawned(spawned)),
            ),
            record(
                "portable profile",
                false,
                serde_json::to_value(&portable).expect("a portable profile serializes"),
            ),
            record(
                "identity intent row",
                false,
                serde_json::to_value(&identity_intent).expect("an identity intent row serializes"),
            ),
            record(
                "placed member spec",
                false,
                serde_json::to_value(&member_spec).expect("a member spec serializes"),
            ),
        ]
    }

    /// A mob whose profiles name no reasoning effort level, and whose resume
    /// overrides do not claim it, stores what the release before the option
    /// stored: no reasoning effort key anywhere, only the three older resume
    /// override values, and provider params that release's strict type
    /// takes, key for key. The same records with a level, or with the
    /// resume override that claims it, are refused by those strict types, so
    /// a level that reached the records without one would be seen here.
    #[test]
    fn a_definition_without_a_level_stores_no_key_the_older_strict_types_refuse() {
        let worker = profile_with_params_and_no_level();
        let records = records_that_store(&worker);
        assert_eq!(records.len(), 7);

        for StoredRecord {
            name,
            holds_definition,
            value,
        } in &records
        {
            let mut level_keys = Vec::new();
            reasoning_effort_key_paths(value, "", &mut level_keys);
            assert!(
                level_keys.is_empty(),
                "{name}: a record without a level has reasoning effort keys at {level_keys:?}: {value}"
            );

            let mut newer_values = Vec::new();
            resume_override_values_outside_the_old_vocabulary(value, "", &mut newer_values);
            assert!(
                newer_values.is_empty(),
                "{name}: resume overrides hold newer values: {newer_values:?}: {value}"
            );

            let mut parts = BeforeProfileParts::default();
            read_profile_parts_as_before(value, "", &mut parts).unwrap_or_else(|error| {
                panic!("{name}: the older strict types refuse the record: {error}: {value}")
            });

            let mut expected_overrides = vec![vec![
                BeforeResumeOverrideField::Model,
                BeforeResumeOverrideField::Provider,
                BeforeResumeOverrideField::ProviderParams,
            ]];
            if *holds_definition {
                // Profiles are stored in name order: "plain", then "worker".
                expected_overrides.insert(0, Vec::new());
            }
            assert_eq!(
                parts,
                BeforeProfileParts {
                    provider_params: vec![BeforeProviderParams {
                        temperature: Some(0.5),
                        top_p: None,
                        max_output_tokens: Some(512),
                        reasoning: None,
                        thinking_budget_tokens: None,
                        provider_tag: None,
                    }],
                    resume_overrides: expected_overrides,
                },
                "{name}: the older strict types read other profile parts: {value}"
            );
        }

        // The stored provider params are, key for key, what that release
        // wrote for the same profile.
        let stored_worker = serde_json::to_value(&worker).expect("a profile serializes");
        assert_eq!(
            stored_worker["provider_params"],
            json!({"temperature": 0.5, "max_output_tokens": 512})
        );
        assert_eq!(
            stored_worker["resume_overrides"],
            json!(["model", "provider", "provider_params"])
        );

        // Control: a level in the provider params is a key the older strict
        // type refuses, in every record.
        let mut leveled = worker.clone();
        leveled
            .provider_params
            .as_mut()
            .expect("the worker profile has provider params")
            .reasoning_effort = Some(meerkat_core::model_profile::capabilities::EffortLevel::High);
        for StoredRecord { name, value, .. } in records_that_store(&leveled) {
            let mut level_keys = Vec::new();
            reasoning_effort_key_paths(&value, "", &mut level_keys);
            assert!(
                level_keys
                    .iter()
                    .any(|path| path.ends_with("/provider_params/reasoning_effort")),
                "{name}: a record with a level stores it in its provider params: {value}"
            );
            let refusal =
                read_profile_parts_as_before(&value, "", &mut BeforeProfileParts::default())
                    .expect_err("the older strict type refuses provider params with a level");
            assert!(
                refusal.contains("provider_params: unknown field `reasoning_effort`"),
                "{name}: {refusal}"
            );
        }

        // Control: the resume override that claims the level is a value the
        // older closed vocabulary refuses, in every record.
        let mut claiming = worker;
        claiming
            .resume_overrides
            .push(crate::profile::ResumeOverrideField::ReasoningEffort);
        for StoredRecord { name, value, .. } in records_that_store(&claiming) {
            let mut newer_values = Vec::new();
            resume_override_values_outside_the_old_vocabulary(&value, "", &mut newer_values);
            assert!(
                newer_values
                    .iter()
                    .any(|found| found.ends_with("/resume_overrides holds \"reasoning_effort\"")),
                "{name}: a record that claims the level stores the claim: {value}"
            );
            let refusal =
                read_profile_parts_as_before(&value, "", &mut BeforeProfileParts::default())
                    .expect_err("the older closed vocabulary refuses the newer value");
            assert!(
                refusal.contains("resume_overrides: unknown variant `reasoning_effort`"),
                "{name}: {refusal}"
            );
        }
    }
}
