//! Roster tracking for active mob members.
//!
//! The `Roster` is a projection built from `MemberSpawned` and `MemberRetired`
//! events.
//!
//! Projection contract:
//! - `Roster` is not canonical transport/comms trust truth.
//! - Canonical wiring side effects (trust edges, notifications, lock discipline)
//!   are performed by runtime orchestration.
//! - `Roster` stores the event/projected peer graph used for read surfaces and
//!   consistency checks.
//! - `wire`/`unwire`/`remove` are projection mutations only.
//! - `kickoff` preserves durable event timestamps for display; runtime read
//!   surfaces project kickoff phase/error from `MobMachineState`.

use crate::event::{MemberRef, MemberWireEdge, MobEvent, MobEventKind};
use crate::ids::{AgentIdentity, AgentRuntimeId, FenceToken, Generation, ProfileName};
use crate::runtime_mode::MobRuntimeMode;
use meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberFence;
use meerkat_core::comms::{PeerId, TrustedPeerDescriptor};
use meerkat_core::time_compat::SystemTime;
use meerkat_core::types::SessionId;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

fn deserialize_optional_peer_id<'de, D>(deserializer: D) -> Result<Option<PeerId>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| PeerId::parse(&value).ok()))
}

/// Resolution state for a member's initial autonomous kickoff turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MobMemberKickoffPhase {
    Pending,
    Starting,
    CallbackPending,
    Started,
    Failed,
    Cancelled,
}

/// Durable projected snapshot of a member's kickoff state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MobMemberKickoffSnapshot {
    /// Durable objective correlation minted for this kickoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    pub phase: MobMemberKickoffPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub updated_at: SystemTime,
}

/// Whether a member's kickoff phases are told to its wired peers.
///
/// A host states it per spawn ([`crate::SpawnMemberSpec::kickoff_notices`]).
/// The choice is recorded with the member, on its `MemberSpawned` row and in
/// the roster, and the member's respawn and rotation keep it. It decides one
/// thing: whether the mob sends the member's peers a lifecycle notice for
/// each phase of its kickoff. The kickoff itself is the same for both
/// values: the first message, the phases MobMachine holds and journals, what
/// a restart reads to run an owed kickoff once, and the member's own status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum KickoffNotices {
    /// Each phase of the member's kickoff is sent to every peer wired to it,
    /// as a one-way lifecycle notice the receiving agent is shown. The
    /// default, and what every release before this type did.
    #[default]
    WiredPeers,
    /// No peer is sent a notice of the member's kickoff.
    Off,
}

impl KickoffNotices {
    /// Whether wired peers are sent the member's kickoff notices.
    #[must_use]
    pub fn tells_wired_peers(self) -> bool {
        matches!(self, Self::WiredPeers)
    }

    /// Whether this is the default, which stored records leave out.
    pub(crate) fn is_wired_peers(&self) -> bool {
        self.tells_wired_peers()
    }
}

/// Local session authority of a member's current generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemberLocalSession {
    /// The generation is bound to this local session.
    Bound(SessionId),
    /// The generation never had a local session.
    NeverBound,
}

/// A single member entry in the roster.
///
/// Public fields use the identity-native model (0.6). Bridge-level fields
/// (`member_ref`, `peer_id`, `external_peer_specs`) are
/// `pub(crate)` for internal dispatch only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RosterEntry {
    // --- Identity-native public fields ---
    /// Stable member identity.
    pub agent_identity: AgentIdentity,
    /// Generation counter for this incarnation.
    pub generation: Generation,
    /// Fence token for stale-command rejection.
    pub fence_token: FenceToken,
    /// Composite runtime id.
    pub agent_runtime_id: AgentRuntimeId,
    /// Profile name this member was spawned from.
    pub role: ProfileName,
    /// Runtime mode for this member.
    pub runtime_mode: MobRuntimeMode,
    /// Set of peer identities this member is wired to.
    pub wired_to: BTreeSet<AgentIdentity>,
    /// Application-defined labels for this member.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Projected kickoff event metadata for autonomous initial turn display.
    ///
    /// `MobMachineState` owns kickoff phase/error truth. Runtime public reads
    /// use this field only as a timestamp hint when the machine has the
    /// matching phase/error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff: Option<MobMemberKickoffSnapshot>,

    // --- Internal bridge fields (pub(crate)) ---
    /// Backend-neutral bridge identity.
    pub(crate) member_ref: MemberRef,
    /// Canonical comms peer identifier when this member exposes a comms runtime.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_peer_id"
    )]
    pub(crate) peer_id: Option<PeerId>,
    /// Transport/auth signing public key for this member's comms runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transport_public_key: Option<String>,
    /// Opaque receiving-runtime fence authorizing retirement of this exact
    /// peer-only incarnation.
    #[serde(skip, default)]
    pub(crate) direct_member_fence: Option<BridgeDirectMemberFence>,
    /// Trusted specs for external peers keyed by their projected peer name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) external_peer_specs: BTreeMap<AgentIdentity, TrustedPeerDescriptor>,
    /// Effective profile override from `SpawnTooling::Profile` resolution.
    ///
    /// When a member is spawned with an explicit tooling profile (inline or realm),
    /// the resolved profile is stored here so respawn/restore can use it instead
    /// of re-resolving from the definition. `None` means the definition profile
    /// (keyed by `self.role`) is authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_profile_override: Option<crate::profile::Profile>,
    /// Field-scoped model override that follows current definition fields for
    /// every other profile property.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_model_override: Option<String>,
    /// The member whose own turn created this one (the `fork_off` source).
    /// Grants that spawner status and retirement over this member only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_by: Option<AgentIdentity>,
    /// Durable record of the fork_off job this member was created to run,
    /// used to re-deliver its outcome after a restart. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_job: Option<crate::runtime::ForkJobRecord>,
    /// The member (and its session) this member was forked from, for a
    /// fork-derived member seated with its source's build inheritance; every
    /// rebuild carries it as the build's `fork_source`. Absent for every other
    /// member (see [`crate::runtime::ForkBuildInheritance`] for which seatings
    /// carry it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_source: Option<meerkat_core::ForkBuildSource>,
    /// Where a fork-derived member's seated per-spawn overlay came from,
    /// which decides where a rebuild re-derives it from. Meaningful only with
    /// `fork_source`; the default (`source`) is omitted from the serialized
    /// entry.
    #[serde(
        default,
        skip_serializing_if = "crate::runtime::ForkOverlayOrigin::is_source"
    )]
    pub fork_overlay: crate::runtime::ForkOverlayOrigin,
    /// Whether the mob definition's wiring rules apply to this member, from
    /// its `MemberSpawned` row (see [`crate::DefinitionWiring`]). Read-only:
    /// MobMachine holds the exempt members, and a respawn of the member keeps
    /// it. The default (`applies`) is omitted from the serialized entry.
    #[serde(default, skip_serializing_if = "crate::DefinitionWiring::is_applies")]
    pub definition_wiring: crate::DefinitionWiring,
    /// The decision whose approval branch this member is: its typed creation
    /// source, from its `MemberSpawned` row, which only the branch's own
    /// opening records ([`Self::approval_branch`]).
    #[serde(skip)]
    pub(crate) approval_branch: Option<meerkat_core::approval::decision::DecisionId>,
    /// Whether this member's lineage runs under a host's tool dispatch
    /// admission, from its `MemberSpawned` row
    /// (`MemberSpawnedEvent::dispatch_admission_lineage`). A projection
    /// only: MobMachine holds the record for the member's incarnation
    /// (`member_dispatch_admission_lineage`), which every verdict on the
    /// member's builds reads; nothing decides from this field.
    /// Internal: never on a public surface.
    #[serde(skip, default)]
    pub(crate) dispatch_admission_lineage: bool,
}

impl RosterEntry {
    /// The decision whose approval branch this member is, when its typed
    /// creation source records one: only
    /// [`crate::MobHandle::open_approval_branch`] seats such a member, and
    /// nothing wires, unwires or respawns it.
    #[must_use]
    pub fn approval_branch(&self) -> Option<&meerkat_core::approval::decision::DecisionId> {
        self.approval_branch.as_ref()
    }
}

/// Directed projection presence state for an undirected peer edge.
///
/// Parameters for adding a new member to the roster.
pub(crate) struct RosterAddEntry {
    pub(crate) agent_identity: AgentIdentity,
    pub(crate) generation: Generation,
    pub(crate) fence_token: FenceToken,
    pub(crate) agent_runtime_id: AgentRuntimeId,
    pub(crate) role: ProfileName,
    pub(crate) runtime_mode: MobRuntimeMode,
    pub(crate) member_ref: MemberRef,
    pub(crate) peer_id: Option<PeerId>,
    pub(crate) transport_public_key: Option<String>,
    pub(crate) direct_member_fence: Option<BridgeDirectMemberFence>,
    pub(crate) labels: BTreeMap<String, String>,
    pub(crate) effective_profile_override: Option<crate::profile::Profile>,
    pub(crate) effective_model_override: Option<String>,
    pub(crate) spawned_by: Option<AgentIdentity>,
    pub(crate) fork_job: Option<crate::runtime::ForkJobRecord>,
    pub(crate) fork_source: Option<meerkat_core::ForkBuildSource>,
    pub(crate) fork_overlay: crate::runtime::ForkOverlayOrigin,
    pub(crate) definition_wiring: crate::DefinitionWiring,
    pub(crate) approval_branch: Option<meerkat_core::approval::decision::DecisionId>,
    pub(crate) dispatch_admission_lineage: bool,
}

/// Tracks active members and their wiring in a mob.
///
/// Built by replaying events. Shared via `Arc<RwLock<Roster>>` between
/// the actor (writes) and handle (reads).
///
/// Keyed by `AgentIdentity`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Roster {
    entries: BTreeMap<AgentIdentity, RosterEntry>,
    #[serde(skip)]
    pub(crate) creation_history: std::sync::Arc<crate::member_creation::MemberCreationProjection>,
    /// The prompt of the kickoff each member's incarnation owes, with that
    /// incarnation's generation, from its `MemberSpawned` row
    /// (`MemberSpawnedEvent::kickoff_prompt`). MobMachine owns whether the
    /// kickoff is still owed; this is only its content.
    #[serde(skip)]
    owed_kickoff_prompts:
        BTreeMap<AgentIdentity, (Generation, crate::event::RecordedKickoffPrompt)>,
    /// The members whose incarnation was spawned with kickoff notices off,
    /// with that incarnation's generation, from its `MemberSpawned` row
    /// (`MemberSpawnedEvent::kickoff_notices`). A member that is not here
    /// tells its wired peers, the default. The mob actor reads it where it
    /// realizes a kickoff notice, and a respawn and a rotation read it for
    /// the member's successor. MobMachine holds no copy: it emits the
    /// notice effect for every kickoff phase of every member, and no
    /// kickoff phase and no recovery step reads this record.
    #[serde(skip)]
    silent_kickoffs: BTreeMap<AgentIdentity, Generation>,
    /// The continuity intent each member's incarnation was spawned with, with
    /// that incarnation's generation, from its `MemberSpawned` row
    /// (`MemberSpawnedEvent::continuity_intent`): a same-session successor
    /// keeps the intent of the incarnation it replaces.
    #[serde(skip)]
    spawn_continuity: BTreeMap<AgentIdentity, (Generation, crate::runtime::SpawnContinuityIntent)>,
    /// The role each member's current incarnation declares to its session's
    /// next build, with that incarnation's generation, from its
    /// `MemberSpawned` row (`MemberSpawnedEvent::resume_from_role`): the
    /// role the session was last built under, when a same-session successor
    /// took another one. A session already built under the member's role
    /// reads the declaration as nothing to migrate.
    #[serde(skip)]
    resume_from_roles: BTreeMap<AgentIdentity, (Generation, ProfileName)>,
    /// The build each identity's incarnation applies at its builds on a
    /// session a build created, with that incarnation's generation, from
    /// its `MemberSpawned` row (`MemberSpawnedEvent::seat_build_inputs` on
    /// a row whose session is not unborn): a same-session successor's
    /// declared role migration carries its composed build so. Every build
    /// of that incarnation sets it on its request before the host's spawn
    /// customizer is asked ([`Self::next_build`]).
    #[serde(skip)]
    incarnation_builds: BTreeMap<AgentIdentity, (Generation, Arc<crate::runtime::SeatBuild>)>,
    /// What each unborn seat session carries to its first build, keyed by
    /// the session: the build inputs its seat rows journaled
    /// (`MemberSpawnedEvent::seat_build_inputs`, a later seat of the same
    /// never-born session overlaying what its own spec names) and, in the
    /// process that seated it, the process-local inputs the actor adds
    /// ([`Self::retain_seat_local_build_inputs`]). It outlives a retirement
    /// of its member before the first build (only the process-local inputs
    /// go with the member), and the session's born row removes it.
    /// MobMachine owns whether the session is unborn; this is only what its
    /// first build applies.
    #[serde(skip)]
    seat_builds: BTreeMap<SessionId, Arc<crate::runtime::SeatBuild>>,
    /// The labels each identity's last seat row carries, with that row's
    /// generation, from its `MemberSpawned` row (`MemberSpawnedEvent::labels`).
    /// A member's entry reads the same labels until a store-owned
    /// identity's update moves its row: the entry then follows the row
    /// ([`Self::set_store_owned_seat_labels`]) and this keeps what the
    /// journal's seat row holds, which is what a label restamp is owed
    /// against ([`Self::seat_row_labels`]).
    #[serde(skip)]
    seat_row_labels: BTreeMap<AgentIdentity, (Generation, BTreeMap<String, String>)>,
    /// The identities whose member's last seat row is still the one its
    /// entry into store custody found: the binding row of that entry (a
    /// `MemberSessionBindingRecovered` row with the Created origin, which
    /// an adoption writes, and an import that binds a record in place to a
    /// seated member) records the identity, and its member's next seat
    /// row, or the retirement of that incarnation, lets it go
    /// ([`Self::seat_is_as_adopted`]).
    #[serde(skip)]
    seats_as_adopted: BTreeSet<AgentIdentity>,
    /// Who seated each identity's member, as its last seat row reads
    /// ([`crate::MemberSeat`]), with that row's incarnation and session.
    /// [`Self::seat`] answers it only for the roster's entry at that same
    /// generation. Each seat row replaces it in the row's own step, live
    /// and on replay; it is kept past a retirement only so that the
    /// runtime's own successor of exactly that incarnation reads as the
    /// seat it follows, and a mob reset forgets it.
    #[serde(skip)]
    seats: BTreeMap<AgentIdentity, crate::runtime::SeatReading>,
    /// The sessions whose member comms endpoint (and so its public key) a
    /// journal row of this mob recorded: a `MemberSpawned` or a
    /// `MemberSessionBindingRecovered` row naming the session with its
    /// endpoint, or a `MemberRetirementStarted` row with the retiring
    /// runtime's endpoint. Peers of this mob trusted that key, so a seat of
    /// such a session never mints another one.
    #[serde(skip)]
    sessions_with_recorded_endpoint: BTreeSet<SessionId>,
}

/// Whether a kickoff whose last journal row is at `phase` is one a start
/// holds as owed. MobMachine holds two phases so (`member_kickoff_pending`,
/// `member_kickoff_starting`), counts them as work of the mob and wakes
/// the member for them: `Pending` (the kickoff was recorded) and `Starting`
/// (it was marked before its input was admitted; the row says the
/// admission was about to be made, not that it was). Every later row
/// (`Started`, `CallbackPending`, `Failed`, `Cancelled`) records the
/// kickoff's outcome.
pub(crate) fn kickoff_row_is_owed(phase: MobMemberKickoffPhase) -> bool {
    matches!(
        phase,
        MobMemberKickoffPhase::Pending | MobMemberKickoffPhase::Starting
    )
}

/// Where the journal's last epoch starts: after its last `MobReset`, or at
/// its first event when it holds none. A start replays member lifecycle
/// from there.
pub(crate) fn last_epoch_start(events: &[MobEvent]) -> usize {
    events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |pos| pos + 1)
}

/// Retirement markers in one epoch of the journal. Recovery also checks
/// remote checkpoints against the same set of completed generations.
/// Only membership uses hashing. Replay order follows the journal.
pub(crate) struct RetirementReplay<'a> {
    pub(crate) completed: HashSet<(&'a str, Generation)>,
    pub(crate) pending_starts: BTreeSet<usize>,
}

pub(crate) fn retirement_replay(events: &[MobEvent]) -> RetirementReplay<'_> {
    // A retired row anywhere in this epoch settles the whole pair, even
    // if another start for that generation follows it.
    let completed: HashSet<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberRetired {
                agent_identity,
                generation,
                ..
            } => Some((agent_identity.as_str(), *generation)),
            _ => None,
        })
        .collect();
    let mut seen = HashSet::new();
    let pending_starts = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| match &event.kind {
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                generation,
                ..
            } => {
                let key = (agent_identity.as_str(), *generation);
                (!completed.contains(&key) && seen.insert(key)).then_some(at)
            }
            _ => None,
        })
        .collect();
    RetirementReplay {
        completed,
        pending_starts,
    }
}

/// The first start of each still-pending pair in the last epoch
/// ([`last_epoch_start`]), as recovered by `recover_pending_member_retirements`.
fn pending_retirement_starts(events: &[MobEvent]) -> BTreeSet<usize> {
    retirement_replay(events).pending_starts
}

impl Roster {
    /// Create an empty roster.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a roster from a sequence of mob events.
    pub fn project(events: &[MobEvent]) -> Self {
        let mut roster = Self::new();
        for event in events {
            roster.apply(event);
        }
        roster
    }

    /// The members a start of the mob would read on its roster, from the
    /// journal `events` and the store-owned identity rows `label_rows`
    /// alone, as cold rows ([`crate::StoredRosterMember`]) in the order of
    /// their identities. Nothing here is a second rule: each fact is
    /// computed by the function a start computes it with.
    ///
    /// - The entries are the roster the whole journal projects
    ///   ([`Self::project`]).
    /// - The labels follow the identity rows where a start makes them
    ///   ([`Self::follow_identity_row_labels`]): in the journal's last
    ///   epoch of a running or stopped mob whose storage is not being
    ///   finalized for a destroy.
    /// - `retirement_started` marks the member whose retirement a start
    ///   would recover as pending ([`pending_retirement_starts`] over the
    ///   last epoch, [`last_epoch_start`]): a retirement-started row of its
    ///   identity and generation with no retired row of the same pair. A
    ///   row before the last reset, and a row of a pair whose retirement
    ///   ended, say nothing of the member seated now.
    /// - `kickoff_owed` marks the member whose kickoff a start would hold
    ///   as owed ([`kickoff_row_is_owed`]): the entry's last kickoff row is
    ///   the one a start replays last for it. A seat row of a later
    ///   incarnation starts the entry with none, and a reset row (an older
    ///   store's) leaves it none, as a start's replay of each does.
    /// - `seat` is the seat record this projection reads for the entry's
    ///   incarnation ([`Self::seat`]), which is what a running mob's handle
    ///   answers for the member.
    pub(crate) fn stored_members_with_seats(
        events: &[MobEvent],
        label_rows: &[(AgentIdentity, crate::identity::SeatLabelRow<'_>)],
    ) -> Vec<crate::StoredSeatedMember> {
        let mut roster = Self::project(events);
        let epoch = &events[last_epoch_start(events)..];
        let phase = crate::runtime::recovered_public_phase_from_events(epoch);
        let destroy_storage_finalizing = epoch
            .iter()
            .any(|event| matches!(event.kind, MobEventKind::MobDestroyStorageFinalizing));
        if matches!(phase, crate::MobState::Running | crate::MobState::Stopped)
            && !destroy_storage_finalizing
        {
            for (identity, row) in label_rows {
                roster.follow_identity_row_labels(identity, row);
            }
        }
        let retiring: BTreeSet<(&AgentIdentity, Generation)> = if matches!(
            phase,
            crate::MobState::Running | crate::MobState::Stopped | crate::MobState::Completed
        ) {
            pending_retirement_starts(epoch)
                .into_iter()
                .filter_map(|at| match &epoch.get(at)?.kind {
                    MobEventKind::MemberRetirementStarted {
                        agent_identity,
                        generation,
                        ..
                    } => Some((agent_identity, *generation)),
                    _ => None,
                })
                .collect()
        } else {
            BTreeSet::new()
        };
        roster
            .list_all()
            .map(|entry| crate::StoredSeatedMember {
                member: crate::StoredRosterMember {
                    agent_identity: entry.agent_identity.clone(),
                    generation: entry.generation,
                    role: entry.role.clone(),
                    labels: entry.labels.clone(),
                    spawned_by: entry.spawned_by.clone(),
                    fork_source: entry.fork_source.clone(),
                    bridge_session_id: entry.member_ref.bridge_session_id().cloned(),
                    retirement_started: retiring
                        .contains(&(&entry.agent_identity, entry.generation)),
                    kickoff_owed: entry
                        .kickoff
                        .as_ref()
                        .is_some_and(|kickoff| kickoff_row_is_owed(kickoff.phase)),
                },
                seat: roster.seat(&entry.agent_identity).cloned(),
            })
            .collect()
    }

    /// The cold rows of [`Self::stored_members_with_seats`] without their
    /// seats: what the rows of this module read.
    #[cfg(test)]
    pub(crate) fn stored_members(
        events: &[MobEvent],
        label_rows: &[(AgentIdentity, crate::identity::SeatLabelRow<'_>)],
    ) -> Vec<crate::StoredRosterMember> {
        Self::stored_members_with_seats(events, label_rows)
            .into_iter()
            .map(|seated| seated.member)
            .collect()
    }

    /// Let `agent_identity`'s roster entry read the labels of its
    /// store-owned row `row`, where the row is the identity's record for
    /// them: the row records that its seat is owed a label restamp, or an
    /// adoption from a roster spec wrote it and the member's last seat row
    /// is still the one the adoption found ([`Self::seat_is_as_adopted`]).
    /// Every other seat is left as the journal projected it. Answers
    /// whether the entry changed. The one rule of a start and of a cold
    /// read of the stored roster ([`Self::stored_members`]).
    pub(crate) fn follow_identity_row_labels(
        &mut self,
        agent_identity: &AgentIdentity,
        row: &crate::identity::SeatLabelRow<'_>,
    ) -> bool {
        if row.label_restamp_owed
            || (row.adopted_from_roster && self.seat_is_as_adopted(agent_identity))
        {
            self.set_store_owned_seat_labels(agent_identity, row.labels)
        } else {
            false
        }
    }

    /// Apply a single event to update roster state.
    pub fn apply(&mut self, event: &MobEvent) {
        match &event.kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                // What the row records besides its entry; a row with no
                // member ref adds no entry ([`Self::record_spawn_row`]).
                let Some(member_ref) = self.record_spawn_row(event) else {
                    return;
                };
                self.add(RosterAddEntry {
                    agent_identity: member_spawned.agent_identity.clone(),
                    generation: member_spawned.generation,
                    fence_token: member_spawned.fence_token,
                    agent_runtime_id: member_spawned.agent_runtime_id.clone(),
                    role: member_spawned.role.clone(),
                    runtime_mode: member_spawned.runtime_mode,
                    member_ref,
                    peer_id: None,
                    transport_public_key: None,
                    direct_member_fence: member_spawned.direct_member_fence.clone(),
                    labels: member_spawned.labels.clone(),
                    // Durable single owner: replay repopulates the per-spawn
                    // override so restarts without a SpawnMemberCustomizer
                    // keep per-spawn declarative tooling.
                    effective_profile_override: member_spawned.effective_profile_override.clone(),
                    effective_model_override: member_spawned.effective_model_override.clone(),
                    spawned_by: member_spawned.spawned_by.clone(),
                    fork_job: member_spawned.fork_job.clone(),
                    fork_source: member_spawned.fork_source.clone(),
                    fork_overlay: member_spawned.fork_overlay,
                    definition_wiring: member_spawned.definition_wiring,
                    approval_branch: member_spawned.approval_branch().cloned(),
                    dispatch_admission_lineage: member_spawned.dispatch_admission_lineage(),
                });
            }
            // Retirement admission is not roster terminality. Keep the spawn
            // projection intact so a restart retains the cleanup anchor.
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                generation,
                releasing,
                session_id,
                retiring_peer_endpoint,
                ..
            } => {
                // The retiring runtime's endpoint: an older journal may record
                // a member's endpoint only here.
                if retiring_peer_endpoint.is_some() {
                    let retiring_session = session_id
                        .clone()
                        .or_else(|| releasing.clone())
                        .or_else(|| {
                            self.entries
                                .get(agent_identity)
                                .filter(|entry| entry.generation == *generation)
                                .and_then(|entry| entry.member_ref.bridge_session_id().cloned())
                        });
                    if let Some(retiring_session) = retiring_session {
                        self.sessions_with_recorded_endpoint
                            .insert(retiring_session);
                    }
                }
            }
            MobEventKind::RemoteMemberRuntimeRetired { .. }
            | MobEventKind::RemoteMemberSupervisorRevoked { .. } => {}
            MobEventKind::MemberRetired {
                agent_identity,
                generation,
                ..
            } => {
                // A delayed completion for an older runtime generation must
                // never erase a newer incarnation of the same stable identity.
                if let Some(entry) = self
                    .entries
                    .get(agent_identity)
                    .filter(|entry| entry.generation == *generation)
                {
                    // A seat session its member never built keeps its
                    // journaled inputs for a later seat of it; the
                    // process-local ones were the retired member's.
                    if let Some(session_id) = entry.member_ref.bridge_session_id().cloned() {
                        self.drop_seat_local_build_inputs(&session_id);
                    }
                    self.remove_by_identity(agent_identity);
                }
                if self
                    .owed_kickoff_prompts
                    .get(agent_identity)
                    .is_some_and(|(owed, _)| owed == generation)
                {
                    self.owed_kickoff_prompts.remove(agent_identity);
                }
                if self.silent_kickoffs.get(agent_identity) == Some(generation) {
                    self.silent_kickoffs.remove(agent_identity);
                }
                if self
                    .spawn_continuity
                    .get(agent_identity)
                    .is_some_and(|(spawned, _)| spawned == generation)
                {
                    self.spawn_continuity.remove(agent_identity);
                }
                if self
                    .resume_from_roles
                    .get(agent_identity)
                    .is_some_and(|(spawned, _)| spawned == generation)
                {
                    self.resume_from_roles.remove(agent_identity);
                }
                if self
                    .incarnation_builds
                    .get(agent_identity)
                    .is_some_and(|(spawned, _)| spawned == generation)
                {
                    self.incarnation_builds.remove(agent_identity);
                }
                if self
                    .seat_row_labels
                    .get(agent_identity)
                    .is_some_and(|(spawned, _)| spawned == generation)
                {
                    self.seat_row_labels.remove(agent_identity);
                    // The seat row goes, and with it the mark that it is
                    // the seat an entry into store custody found.
                    self.seats_as_adopted.remove(agent_identity);
                }
            }
            MobEventKind::RespawnTopologyAbandoned { agent_identity, .. } => {
                // A stale abandonment marker can replay after a successor
                // spawn. Presence is therefore the fence: keep all topology
                // when any current incarnation is projected. Once the member
                // is absent, prune every remaining incident projection,
                // including an external descriptor keyed by the same stable
                // identity.
                if !self.entries.contains_key(agent_identity) {
                    for entry in self.entries.values_mut() {
                        entry.wired_to.remove(agent_identity);
                        entry.external_peer_specs.remove(agent_identity);
                    }
                }
            }
            MobEventKind::MemberReset {
                agent_identity,
                new_generation,
                fence_token,
                agent_runtime_id,
                ..
            } => {
                if let Some(entry) = self.entries.get_mut(agent_identity) {
                    entry.generation = *new_generation;
                    entry.fence_token = *fence_token;
                    entry.agent_runtime_id = agent_runtime_id.clone();
                    // A start's replay of this row clears every kickoff the
                    // machine held for the member
                    // (`RecoverRosterMemberResetRunning`): the entry's
                    // kickoff goes with it, so that it stays the one a
                    // start replays last for the member.
                    entry.kickoff = None;
                }
            }
            MobEventKind::MemberSessionBindingRecovered(recovered) => {
                self.creation_history.recover_binding(
                    &event.mob_id,
                    recovered,
                    self.entries.get(&recovered.agent_identity),
                );
                if let Some(bridge_session_id) = recovered.bridge_session_id() {
                    self.set_bridge_session_id(
                        &recovered.agent_identity,
                        bridge_session_id.clone(),
                    );
                    // The born row: the first build created the session and
                    // applied what its seat carried.
                    if recovered.records_seat_session_born() {
                        self.seat_builds.remove(bridge_session_id);
                    }
                    if recovered.member_peer_endpoint.is_some() {
                        self.sessions_with_recorded_endpoint
                            .insert(bridge_session_id.clone());
                    }
                }
                // An adoption into store custody (the row's Created origin)
                // makes the member a host root, live and on replay: its
                // former spawner no longer reaches it.
                if recovered.identity_entry == Some(crate::runtime::IdentityEntryOrigin::Created) {
                    if let Some(entry) = self.entries.get_mut(&recovered.agent_identity) {
                        entry.spawned_by = None;
                    }
                    if let Some(reading) = self.seats.get_mut(&recovered.agent_identity) {
                        reading.seat =
                            crate::MemberSeat::from_older_row(crate::MemberSeatKind::Host, false);
                    }
                    // The member's last seat row is the one this adoption
                    // found, until its next seat row.
                    self.seats_as_adopted
                        .insert(recovered.agent_identity.clone());
                }
            }
            MobEventKind::MemberKickoffUpdated { member, kickoff } => {
                self.set_kickoff_by_identity(member, Some(kickoff.clone()));
            }
            MobEventKind::MembersWired { a, b } => {
                // Project wiring edge into both endpoints' `wired_to` sets.
                // Restored as part of #29 D-roster-wiring-projection (the
                // edges were DSL-emit observability restored by #27; the
                // Roster projection was the missing half that left
                // `wired_to` empty for all readers).
                if let Some(entry) = self.entries.get_mut(a) {
                    entry.wired_to.insert(b.clone());
                }
                if let Some(entry) = self.entries.get_mut(b) {
                    entry.wired_to.insert(a.clone());
                }
            }
            MobEventKind::MembersWiredBatch { edges } => {
                for edge in edges {
                    if let Some(entry) = self.entries.get_mut(&edge.a) {
                        entry.wired_to.insert(edge.b.clone());
                    }
                    if let Some(entry) = self.entries.get_mut(&edge.b) {
                        entry.wired_to.insert(edge.a.clone());
                    }
                }
            }
            MobEventKind::MembersUnwired { a, b } => {
                if let Some(entry) = self.entries.get_mut(a) {
                    entry.wired_to.remove(b);
                }
                if let Some(entry) = self.entries.get_mut(b) {
                    entry.wired_to.remove(a);
                }
            }
            MobEventKind::ExternalPeerWired { local, spec } => {
                // External wire: project the descriptor into the local
                // member's `external_peer_specs` and add the external
                // peer's name (as AgentIdentity) to `wired_to`. Resume
                // path replays these events to reinstate trust without
                // consulting a live comms runtime.
                if let Err(reason) =
                    TrustedPeerDescriptor::validate_pubkey_for_peer_id(spec.peer_id, &spec.pubkey)
                {
                    tracing::warn!(
                        local = %local,
                        peer_id = %spec.peer_id,
                        peer_name = %spec.name,
                        reason = %reason,
                        "skipping invalid ExternalPeerWired descriptor during roster projection"
                    );
                    return;
                }
                if let Some(entry) = self.entries.get_mut(local) {
                    let external_identity = AgentIdentity::from(spec.name.as_str());
                    entry.wired_to.insert(external_identity.clone());
                    entry
                        .external_peer_specs
                        .insert(external_identity, spec.clone());
                }
            }
            MobEventKind::ExternalPeerUnwired { local, peer_name } => {
                if let Some(entry) = self.entries.get_mut(local) {
                    let external_identity = AgentIdentity::from(peer_name.as_str());
                    entry.wired_to.remove(&external_identity);
                    entry.external_peer_specs.remove(&external_identity);
                }
            }
            MobEventKind::MobReset => {
                self.entries.clear();
                self.owed_kickoff_prompts.clear();
                self.silent_kickoffs.clear();
                self.spawn_continuity.clear();
                self.resume_from_roles.clear();
                self.incarnation_builds.clear();
                self.seat_builds.clear();
                self.seat_row_labels.clear();
                self.seats_as_adopted.clear();
                self.seats.clear();
                self.sessions_with_recorded_endpoint.clear();
            }
            _ => {}
        }
    }

    /// Add a member to the roster.
    pub(crate) fn add(&mut self, entry: RosterAddEntry) -> bool {
        let identity = entry.agent_identity.clone();
        self.entries
            .insert(
                identity,
                RosterEntry {
                    agent_identity: entry.agent_identity,
                    generation: entry.generation,
                    fence_token: entry.fence_token,
                    agent_runtime_id: entry.agent_runtime_id,
                    role: entry.role,
                    member_ref: entry.member_ref,
                    runtime_mode: entry.runtime_mode,
                    peer_id: entry.peer_id,
                    transport_public_key: entry.transport_public_key,
                    direct_member_fence: entry.direct_member_fence,
                    wired_to: BTreeSet::new(),
                    external_peer_specs: BTreeMap::new(),
                    labels: entry.labels,
                    kickoff: None,
                    effective_profile_override: entry.effective_profile_override,
                    effective_model_override: entry.effective_model_override,
                    spawned_by: entry.spawned_by,
                    fork_job: entry.fork_job,
                    fork_source: entry.fork_source,
                    fork_overlay: entry.fork_overlay,
                    definition_wiring: entry.definition_wiring,
                    approval_branch: entry.approval_branch,
                    dispatch_admission_lineage: entry.dispatch_admission_lineage,
                },
            )
            .is_none()
    }

    /// Build a read projection from already-materialized entries.
    pub(crate) fn from_projected_entries(entries: impl IntoIterator<Item = RosterEntry>) -> Self {
        let mut projected = Self {
            creation_history: Default::default(),
            owed_kickoff_prompts: BTreeMap::new(),
            silent_kickoffs: BTreeMap::new(),
            spawn_continuity: BTreeMap::new(),
            resume_from_roles: BTreeMap::new(),
            incarnation_builds: BTreeMap::new(),
            seat_builds: BTreeMap::new(),
            seat_row_labels: BTreeMap::new(),
            seats_as_adopted: BTreeSet::new(),
            seats: BTreeMap::new(),
            sessions_with_recorded_endpoint: BTreeSet::new(),
            entries: entries
                .into_iter()
                .map(|entry| (entry.agent_identity.clone(), entry))
                .collect(),
        };
        let identities = projected.entries.keys().cloned().collect::<BTreeSet<_>>();
        for entry in projected.entries.values_mut() {
            entry
                .wired_to
                .retain(|identity| identities.contains(identity));
        }
        projected
    }

    /// Remove a member by AgentIdentity.
    pub fn remove_by_identity(&mut self, identity: &AgentIdentity) {
        if self.entries.remove(identity).is_some() {
            // Remove this identity from all other entries' wired_to sets
            for entry in self.entries.values_mut() {
                entry.wired_to.remove(identity);
            }
        }
    }

    /// Remove a member — delegates to identity-based removal.
    pub(crate) fn remove(&mut self, agent_identity: &AgentIdentity) {
        self.remove_by_identity(agent_identity);
    }

    /// Resolve an identity — returns the canonical identity if present.
    #[cfg(test)]
    pub(crate) fn resolve_identity(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<&AgentIdentity> {
        self.entries.get(agent_identity).map(|e| &e.agent_identity)
    }

    /// Get a roster entry by AgentIdentity.
    pub fn get_by_identity(&self, identity: &AgentIdentity) -> Option<&RosterEntry> {
        self.entries.get(identity)
    }

    /// Get a mutable roster entry by AgentIdentity.
    pub(crate) fn get_by_identity_mut(
        &mut self,
        identity: &AgentIdentity,
    ) -> Option<&mut RosterEntry> {
        self.entries.get_mut(identity)
    }

    /// Returns `true` when every projected edge is reciprocal and endpoint-present.
    pub fn is_wiring_projection_consistent(&self) -> bool {
        self.wiring_projection_inconsistencies().is_empty()
    }

    /// Returns canonicalized endpoint pairs with projection inconsistencies.
    pub fn wiring_projection_inconsistencies(&self) -> Vec<(AgentIdentity, AgentIdentity)> {
        let mut inconsistencies = BTreeSet::<(AgentIdentity, AgentIdentity)>::new();
        for (a_id, a_entry) in &self.entries {
            for b_id in &a_entry.wired_to {
                if let Some(b_entry) = self.entries.get(b_id)
                    && !b_entry.wired_to.contains(a_id)
                {
                    let pair = if a_id <= b_id {
                        (a_id.clone(), b_id.clone())
                    } else {
                        (b_id.clone(), a_id.clone())
                    };
                    inconsistencies.insert(pair);
                }
            }
        }
        inconsistencies.into_iter().collect()
    }

    /// Debug-only assertion helper for projection consistency checks.
    pub fn debug_assert_wiring_projection_consistent(&self) {
        let _ = self;
        #[cfg(debug_assertions)]
        {
            let inconsistencies = self.wiring_projection_inconsistencies();
            debug_assert!(
                inconsistencies.is_empty(),
                "roster wiring projection is inconsistent: {inconsistencies:?}"
            );
        }
    }

    /// Get a roster entry by identity.
    #[doc(hidden)]
    pub fn get(&self, agent_identity: &AgentIdentity) -> Option<&RosterEntry> {
        self.entries.get(agent_identity)
    }

    /// The prompt of the kickoff the current incarnation of `agent_identity`
    /// owes, when its `MemberSpawned` row named one. Whether the kickoff is
    /// still owed is MobMachine's (`member_kickoff_pending`).
    pub(crate) fn owed_kickoff_prompt(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<&crate::event::RecordedKickoffPrompt> {
        let (generation, prompt) = self.owed_kickoff_prompts.get(agent_identity)?;
        (self.entries.get(agent_identity)?.generation == *generation).then_some(prompt)
    }

    /// Whether the kickoff phases of the current incarnation of
    /// `agent_identity` are told to its wired peers, from its `MemberSpawned`
    /// row: the host's choice at the spawn that seated it. The default for a
    /// member the roster does not hold, and for a row that is not the
    /// current incarnation's.
    pub(crate) fn kickoff_notices(&self, agent_identity: &AgentIdentity) -> crate::KickoffNotices {
        let recorded = self.silent_kickoffs.get(agent_identity);
        let current = self
            .entries
            .get(agent_identity)
            .map(|entry| &entry.generation);
        if recorded.is_some() && recorded == current {
            crate::KickoffNotices::Off
        } else {
            crate::KickoffNotices::WiredPeers
        }
    }

    /// The continuity intent the current incarnation of `agent_identity` was
    /// spawned with, from its `MemberSpawned` row. `None` when the roster
    /// holds no incarnation of the identity, or the row is not the current
    /// incarnation's.
    pub(crate) fn spawn_continuity_intent(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<&crate::runtime::SpawnContinuityIntent> {
        let (generation, intent) = self.spawn_continuity.get(agent_identity)?;
        (self.entries.get(agent_identity)?.generation == *generation).then_some(intent)
    }

    /// The role the current incarnation of `agent_identity` declares to its
    /// session's next build (`MemberLaunchMode::Resume::resume_from_role`),
    /// from its `MemberSpawned` row: the role its session was last built
    /// under, when a same-session successor took another one. `None` when
    /// the incarnation declares none.
    pub(crate) fn resume_from_role(&self, agent_identity: &AgentIdentity) -> Option<&ProfileName> {
        let (generation, role) = self.resume_from_roles.get(agent_identity)?;
        (self.entries.get(agent_identity)?.generation == *generation).then_some(role)
    }

    /// What the next build of `agent_identity`'s current incarnation sets on
    /// its request before the host's spawn customizer is asked: what its
    /// unborn session carries to its first build ([`Self::seat_build`]), or,
    /// on a session a build created, the build its own `MemberSpawned` row
    /// carried (a same-session successor's declared role migration), which
    /// every build of that incarnation applies.
    pub(crate) fn next_build(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<Arc<crate::runtime::SeatBuild>> {
        self.seat_build(agent_identity).or_else(|| {
            let (generation, build) = self.incarnation_builds.get(agent_identity)?;
            (self.entries.get(agent_identity)?.generation == *generation).then(|| Arc::clone(build))
        })
    }

    /// What the session `agent_identity` is bound to carries to its first
    /// build, while no build has created it: the inputs its seat named (see
    /// [`crate::runtime::SeatBuild`]). Whether the session is still unborn
    /// is MobMachine's (`member_seat_session_unborn`).
    pub(crate) fn seat_build(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<Arc<crate::runtime::SeatBuild>> {
        let session_id = self
            .entries
            .get(agent_identity)?
            .member_ref
            .bridge_session_id()?;
        self.seat_builds.get(session_id).cloned()
    }

    /// Set the descriptive inputs a store-owned identity's seat carries to
    /// the first build of its session from the identity's row: `context`
    /// and `instructions`, as its spec holds them now (its row is its
    /// record, so a descriptive update applies at the member's next build).
    /// The caller has checked that no build created the session (MobMachine's
    /// `member_seat_session_unborn`); the session's born row drops them, as
    /// it drops every seat's. The seat's other inputs are kept.
    pub(crate) fn set_store_owned_seat_inputs(
        &mut self,
        agent_identity: &AgentIdentity,
        context: Option<serde_json::Value>,
        instructions: Vec<String>,
    ) {
        let Some(session_id) = self
            .entries
            .get(agent_identity)
            .and_then(|entry| entry.member_ref.bridge_session_id())
            .cloned()
        else {
            return;
        };
        let build = self.seat_builds.entry(session_id).or_default();
        let mut next = crate::runtime::SeatBuild::clone(build);
        next.inputs.context = context;
        next.inputs.additional_instructions = Some(instructions);
        *build = Arc::new(next);
    }

    /// Set the labels of a store-owned identity's seat to `labels`, its
    /// row's: the roster entry of `agent_identity` reads them from now on.
    /// Answers whether the entry changed: an identity no member holds, and
    /// a seat that carries them already, change nothing.
    ///
    /// A store-owned member's seat carries its row's labels and no others,
    /// and the row is the identity's record. So the roster follows the row
    /// before any seat row carries the row's labels: in the step that
    /// commits an update of the identity (whatever its member step then
    /// answers: the member released, or left as it is because it holds
    /// work), and at a start for a row
    /// that records its seat is owed a label restamp
    /// (`CreatedIdentityRecord::label_restamp_owed`). An adoption from a
    /// roster spec is such an act too: its commit sets the entry from the
    /// row it wrote, and a start does while the member's last seat row is
    /// still the one the adoption found ([`Self::seat_is_as_adopted`]). No
    /// other seat is touched: a label only a seat carries stays on its
    /// entry. Only the
    /// roster entry changes: no seat row is written, the member keeps its
    /// generation, fence and session, and its live session keeps the labels
    /// it was built with until its next build.
    ///
    /// The roster is not the journal. The journal's last seat row of the
    /// member keeps the labels it was seated with until the member's next
    /// seat row (a respawn, a runtime-mode or role restamp, a rotation, a
    /// reset), and with it its three readers: a predecessor build, which
    /// seats the member from that row; the binding journal's labels
    /// (`MemberBinding::labels`); and the record census
    /// (`IdentityRecordCensus::seats_stale`), which counts the row until
    /// then.
    pub(crate) fn set_store_owned_seat_labels(
        &mut self,
        agent_identity: &AgentIdentity,
        labels: &BTreeMap<String, String>,
    ) -> bool {
        match self.entries.get_mut(agent_identity) {
            Some(entry) if entry.labels != *labels => {
                entry.labels.clone_from(labels);
                true
            }
            _ => false,
        }
    }

    /// Set, on `agent_identity`'s entry, each label its host's declaration
    /// names to the declared value, and answer whether the entry changed: a
    /// key the entry lacks is added, and a key it holds under another value
    /// takes the declared one. Every other key of the entry is left as it
    /// is: a label only the member's seat carries (one the host's build
    /// step added, a mark the host sets on its seats) stays, and so does a
    /// label the declaration stopped naming, since what a declaration named
    /// at the member's seat is recorded nowhere.
    ///
    /// Only the roster entry changes, as when a store-owned identity's
    /// entry follows its row ([`Self::set_store_owned_seat_labels`]): no
    /// seat row is written, the member keeps its generation, fence and
    /// session, and its live session keeps the labels it was built with
    /// until its next build. The journal's last seat row keeps the labels
    /// the member was seated with, so a start projects those again and the
    /// host's next declaration is followed again.
    pub(crate) fn follow_declared_labels(
        &mut self,
        agent_identity: &AgentIdentity,
        declared: &BTreeMap<String, String>,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(agent_identity) else {
            return false;
        };
        let mut changed = false;
        for (key, value) in declared {
            if entry.labels.get(key) != Some(value) {
                entry.labels.insert(key.clone(), value.clone());
                changed = true;
            }
        }
        changed
    }

    /// The labels of `agent_identity`'s last seat row, as the journal holds
    /// them: what the member was last seated with, whatever its entry reads
    /// since ([`Self::set_store_owned_seat_labels`]). The entry's own labels
    /// for a member no spawn row of this projection recorded; `None` for an
    /// identity no member holds.
    pub(crate) fn seat_row_labels(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Option<&BTreeMap<String, String>> {
        let entry = self.entries.get(agent_identity)?;
        Some(
            self.seat_row_labels
                .get(agent_identity)
                .map_or(&entry.labels, |(_, labels)| labels),
        )
    }

    /// Whether `agent_identity`'s last seat row is still the one its
    /// adoption into store custody found: no seat row of its member was
    /// written since. Such a member was seated before its identity had a
    /// row, so its seat row can carry other labels than the row the
    /// adoption wrote. An adoption from a roster spec makes that row the
    /// identity's record, as an update does: the adoption's commit, a start
    /// and a build read such a member's seat labels from the row
    /// ([`Self::set_store_owned_seat_labels`]), and write nothing. An
    /// import that binds a record in place to a seated member writes the
    /// same binding row, so the seat it found is marked too; its labels
    /// are read from the record only when the record says an adoption from
    /// a roster spec wrote it.
    pub(crate) fn seat_is_as_adopted(&self, agent_identity: &AgentIdentity) -> bool {
        self.seats_as_adopted.contains(agent_identity)
    }

    /// The seat record of the member seated under `agent_identity` now: who
    /// seated its life, as its seat rows say ([`crate::MemberSeat`]). `None`
    /// when no member is seated under the name.
    pub(crate) fn seat(&self, agent_identity: &AgentIdentity) -> Option<&crate::MemberSeat> {
        // Only the reading of the entry's own incarnation is answered: a
        // name the roster does not hold, and an entry at another generation
        // than the reading's row, read no seat.
        let entry = self.entries.get(agent_identity)?;
        self.seats
            .get(agent_identity)
            .filter(|reading| reading.generation == entry.generation)
            .map(|reading| &reading.seat)
    }

    /// Whether a journal row of this mob recorded the member comms endpoint
    /// of `session_id` (its public key): peers trusted that key, so a seat of
    /// the session whose key pair is missing is refused rather than given a
    /// new one.
    pub(crate) fn session_endpoint_recorded(&self, session_id: &SessionId) -> bool {
        self.sessions_with_recorded_endpoint.contains(session_id)
    }

    /// Keep `local`, the process-local build inputs of the seat just
    /// committed on the unborn session `session_id`, with what the session
    /// carries to its first build. This process only: they are never
    /// journaled.
    pub(crate) fn retain_seat_local_build_inputs(
        &mut self,
        session_id: &SessionId,
        local: crate::runtime::SeatLocalBuildInputs,
    ) {
        let build = self.seat_builds.entry(session_id.clone()).or_default();
        let mut next = crate::runtime::SeatBuild::clone(build);
        next.local = local;
        *build = Arc::new(next);
    }

    /// Record what a `MemberSpawned` row projects besides its member's
    /// entry: the creation its session records, what its unborn seat
    /// session's first build applies, whether it recorded the session's
    /// comms endpoint, and its incarnation's owed kickoff prompt, spawn
    /// continuity and declared predecessor role. A replay records them with
    /// the entry ([`Self::apply`]). A live spawn records them once its row is
    /// durable and adds the entry at its membership commit, so its
    /// incarnation reads what a replay of its row reads. Returns the row's
    /// member ref. Any other event records nothing, and so does a spawn row
    /// with no member ref beyond its creation: a member with no bridge
    /// member ref cannot be admitted with a real backend identity, so it is
    /// skipped rather than given a synthetic nil-UUID `MemberRef` (the
    /// production spawn path always populates `bridge_member_ref`; an
    /// absent ref only appears in a legacy or malformed stored row).
    pub(crate) fn record_spawn_row(&mut self, event: &MobEvent) -> Option<MemberRef> {
        let MobEventKind::MemberSpawned(member_spawned) = &event.kind else {
            return None;
        };
        self.creation_history.observe(event);
        let Some(member_ref) = member_spawned.bridge_member_ref.clone() else {
            tracing::warn!(
                agent_identity = %member_spawned.agent_identity,
                role = %member_spawned.role,
                "skipping MemberSpawned with no bridge_member_ref during roster projection"
            );
            return None;
        };
        if let Some(session_id) = member_ref.bridge_session_id() {
            self.record_seat_build(session_id, member_spawned);
            if member_spawned.member_peer_endpoint().is_some() {
                self.sessions_with_recorded_endpoint
                    .insert(session_id.clone());
            }
        }
        let identity = &member_spawned.agent_identity;
        self.seat_row_labels.insert(
            identity.clone(),
            (member_spawned.generation, member_spawned.labels.clone()),
        );
        // A new seat row: the seat is no longer the one an adoption found.
        self.seats_as_adopted.remove(identity);
        // Who seated the member, as this row says.
        let session = member_ref.bridge_session_id().cloned();
        let snapshot = session
            .as_ref()
            .and_then(|session_id| self.creation_history.get(session_id).ok().flatten());
        let seat = match member_spawned.seat_lineage() {
            // The record the row stores, when it stores one.
            Some(stored) => crate::MemberSeat::from_stored(stored),
            None => crate::runtime::seat_of_older_row(
                member_spawned,
                snapshot.as_ref(),
                event.cursor,
                self.seats.get(identity),
            ),
        };
        self.seats.insert(
            identity.clone(),
            crate::runtime::SeatReading {
                generation: member_spawned.generation,
                session,
                seat,
            },
        );
        match member_spawned.kickoff_prompt.as_ref() {
            Some(prompt) => {
                self.owed_kickoff_prompts.insert(
                    identity.clone(),
                    (member_spawned.generation, prompt.clone()),
                );
            }
            None => {
                self.owed_kickoff_prompts.remove(identity);
            }
        }
        // The host's choice for this incarnation's kickoff notices, as the
        // row says: each seat row replaces what the last one recorded.
        if member_spawned.kickoff_notices().tells_wired_peers() {
            self.silent_kickoffs.remove(identity);
        } else {
            self.silent_kickoffs
                .insert(identity.clone(), member_spawned.generation);
        }
        self.spawn_continuity.insert(
            identity.clone(),
            (
                member_spawned.generation,
                member_spawned.continuity_intent.clone(),
            ),
        );
        match member_spawned.resume_from_role() {
            Some(role) => {
                self.resume_from_roles
                    .insert(identity.clone(), (member_spawned.generation, role.clone()));
            }
            None => {
                self.resume_from_roles.remove(identity);
            }
        }
        // An unborn session's inputs are its seat build's (above); on a
        // session a build created, they are this incarnation's own.
        match member_spawned
            .seat_build_inputs()
            .filter(|_| !member_spawned.seat_session_unborn())
        {
            Some(inputs) => {
                self.incarnation_builds.insert(
                    identity.clone(),
                    (
                        member_spawned.generation,
                        Arc::new(crate::runtime::SeatBuild {
                            inputs: inputs.clone(),
                            local: crate::runtime::SeatLocalBuildInputs::default(),
                        }),
                    ),
                );
            }
            None => {
                self.incarnation_builds.remove(identity);
            }
        }
        Some(member_ref)
    }

    /// Record what a `MemberSpawned` row's seat carries to the first build
    /// of its session `session_id`: an unborn seat's journaled inputs,
    /// overlaid on what an earlier seat of the same never-born session
    /// recorded. A row whose session exists carries nothing to it.
    fn record_seat_build(
        &mut self,
        session_id: &SessionId,
        member_spawned: &crate::event::MemberSpawnedEvent,
    ) {
        if !member_spawned.seat_session_unborn() {
            self.seat_builds.remove(session_id);
            return;
        }
        let Some(inputs) = member_spawned.seat_build_inputs() else {
            return;
        };
        let build = self.seat_builds.entry(session_id.clone()).or_default();
        let mut next = crate::runtime::SeatBuild::clone(build);
        next.inputs.overlay(inputs);
        *build = Arc::new(next);
    }

    /// Drop the process-local build inputs the unborn session `session_id`
    /// carries, keeping its journaled ones.
    fn drop_seat_local_build_inputs(&mut self, session_id: &SessionId) {
        if let Some(build) = self.seat_builds.get_mut(session_id)
            && !build.local.is_empty()
        {
            *build = Arc::new(crate::runtime::SeatBuild {
                inputs: build.inputs.clone(),
                local: crate::runtime::SeatLocalBuildInputs::default(),
            });
        }
    }

    /// Get a mutable roster entry by identity.
    pub(crate) fn get_mut(&mut self, agent_identity: &AgentIdentity) -> Option<&mut RosterEntry> {
        self.entries.get_mut(agent_identity)
    }

    /// Update the bridge session ID while preserving backend-specific identity.
    pub(crate) fn set_bridge_session_id(
        &mut self,
        agent_identity: &AgentIdentity,
        bridge_session_id: SessionId,
    ) -> bool {
        if let Some(entry) = self.get_mut(agent_identity) {
            entry.member_ref = match &entry.member_ref {
                MemberRef::Session { .. } => MemberRef::from_bridge_session_id(bridge_session_id),
                MemberRef::BackendPeer {
                    peer_id,
                    address,
                    pubkey,
                    bootstrap_token,
                    ..
                } => MemberRef::BackendPeer {
                    peer_id: peer_id.clone(),
                    address: address.clone(),
                    pubkey: *pubkey,
                    bootstrap_token: bootstrap_token.clone(),
                    session_id: Some(bridge_session_id),
                },
            };
            return true;
        }
        false
    }

    /// Update the resolved comms identity for an existing meerkat.
    pub(crate) fn set_comms_identity(
        &mut self,
        agent_identity: &AgentIdentity,
        peer_id: Option<PeerId>,
        transport_public_key: Option<String>,
    ) -> bool {
        if let Some(entry) = self.get_mut(agent_identity) {
            entry.peer_id = peer_id;
            entry.transport_public_key = transport_public_key;
            return true;
        }
        false
    }

    /// Update the projected kickoff state for an existing meerkat.
    pub fn set_kickoff(
        &mut self,
        agent_identity: &AgentIdentity,
        kickoff: Option<MobMemberKickoffSnapshot>,
    ) -> bool {
        if let Some(entry) = self.get_mut(agent_identity) {
            entry.kickoff = kickoff;
            return true;
        }
        false
    }

    /// Update the projected kickoff state for an existing member by identity.
    pub fn set_kickoff_by_identity(
        &mut self,
        identity: &AgentIdentity,
        kickoff: Option<MobMemberKickoffSnapshot>,
    ) -> bool {
        if let Some(entry) = self.get_by_identity_mut(identity) {
            entry.kickoff = kickoff;
            return true;
        }
        false
    }

    /// Replace projected peer-only bindings for machine-selected identities.
    ///
    /// The caller must choose identities from generated `MobMachine` peer
    /// authority. This roster mutation is display/persistence projection only.
    pub fn replace_backend_peer_binding_for_identities(
        &mut self,
        identities: &BTreeSet<AgentIdentity>,
        next_peer_id: &str,
        next_address: &str,
        bootstrap_token: Option<meerkat_contracts::wire::supervisor_bridge::BridgeBootstrapToken>,
        direct_member_fence: Option<BridgeDirectMemberFence>,
    ) -> Vec<(AgentIdentity, Generation, [u8; 32])> {
        let mut updated = Vec::new();
        for identity in identities {
            let Some(entry) = self.entries.get_mut(identity) else {
                continue;
            };
            if let MemberRef::BackendPeer {
                pubkey,
                session_id: None,
                ..
            } = &entry.member_ref
            {
                let pubkey = *pubkey;
                entry.member_ref = MemberRef::BackendPeer {
                    peer_id: next_peer_id.to_string(),
                    address: next_address.to_string(),
                    pubkey,
                    bootstrap_token: bootstrap_token.clone(),
                    session_id: None,
                };
                if let Some(direct_member_fence) = direct_member_fence.as_ref() {
                    entry.direct_member_fence = Some(direct_member_fence.clone());
                }
                updated.push((entry.agent_identity.clone(), entry.generation, pubkey));
            }
        }
        updated
    }

    /// List structural roster entries.
    ///
    /// Lifecycle filtering belongs to the generated `MobMachine` projection; the
    /// roster is only the event-derived membership/read model.
    pub fn list(&self) -> impl Iterator<Item = &RosterEntry> {
        self.entries.values()
    }

    /// List all structural roster entries.
    pub fn list_all(&self) -> impl Iterator<Item = &RosterEntry> {
        self.entries.values()
    }

    /// Find members with a given profile name.
    pub fn by_profile(&self, profile: &ProfileName) -> impl Iterator<Item = &RosterEntry> {
        self.entries.values().filter(move |e| e.role == *profile)
    }

    /// Find the first member matching a label key-value pair.
    pub fn find_by_label(&self, key: &str, value: &str) -> Option<&RosterEntry> {
        self.entries
            .values()
            .find(|e| e.labels.get(key).is_some_and(|v| v == value))
    }

    /// Find all members matching a label key-value pair.
    pub fn find_all_by_label<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> impl Iterator<Item = &'a RosterEntry> {
        self.entries
            .values()
            .filter(move |e| e.labels.get(key).is_some_and(|v| v == value))
    }

    /// Find the first entry whose bridge session matches `session_id`.
    pub fn find_by_bridge_session_id(&self, session_id: &SessionId) -> Option<&RosterEntry> {
        self.entries.values().find(|e| {
            e.member_ref
                .bridge_session_id()
                .is_some_and(|sid| sid == session_id)
        })
    }

    /// Returns `true` if any entry has a matching bridge session ID.
    pub fn has_bridge_session(&self, session_id: &SessionId) -> bool {
        self.find_by_bridge_session_id(session_id).is_some()
    }

    /// Number of structural members in the roster.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the roster has no structural members.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Verify that each entry's key matches its `agent_identity` field.
    pub fn is_index_coherent(&self) -> bool {
        self.entries
            .iter()
            .all(|(key, entry)| *key == entry.agent_identity)
    }
}

impl RosterEntry {
    /// Bridge session ID for this entry's backing session.
    #[doc(hidden)]
    pub fn bridge_session_id(&self) -> Option<&SessionId> {
        self.member_ref.bridge_session_id()
    }

    /// Local session authority of this generation, as its journaled record
    /// states it.
    ///
    /// The member reference starts as the generation's sanitized
    /// `MemberSpawned` reference. Within the retained generation, its session
    /// only ever moves toward `Some`: a journaled `MemberSessionBindingRecovered`
    /// and the restore-time setters can bind or rebind a session, and peer
    /// replacement rewrites only already sessionless references. A backend
    /// peer reference without a session therefore proves the generation was
    /// never bound locally. The machine's current binding map is not this
    /// history: a release during retirement empties it and leaves this
    /// reference bound. A placed member's session lives on its host and is
    /// not described here.
    pub(crate) fn local_session(&self) -> MemberLocalSession {
        match &self.member_ref {
            MemberRef::Session { session_id }
            | MemberRef::BackendPeer {
                session_id: Some(session_id),
                ..
            } => MemberLocalSession::Bound(session_id.clone()),
            MemberRef::BackendPeer {
                session_id: None, ..
            } => MemberLocalSession::NeverBound,
        }
    }

    /// Canonical comms peer ID for this roster entry.
    ///
    /// In an entry a `MobHandle` read returns (`get_member`, `roster`,
    /// `list_all_members`), a member that is not materialized in this
    /// process (Dormant, or Waking) carries the peer id of the endpoint
    /// MobMachine records for it, the one its wake presents, as a live
    /// member carries its live runtime's.
    pub fn peer_id(&self) -> Option<PeerId> {
        self.peer_id
    }

    /// Transport/auth public key for comms wiring, if known. A `MobHandle`
    /// read projects it with [`Self::peer_id`], from the same endpoint.
    pub fn transport_public_key(&self) -> Option<&str> {
        self.transport_public_key.as_deref()
    }

    /// The descriptor of the external peer this member is wired to under
    /// `name` (its `ExternalPeerWired` projection), when one is wired.
    pub fn external_peer_descriptor(&self, name: &str) -> Option<&TrustedPeerDescriptor> {
        self.external_peer_specs.get(&AgentIdentity::from(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{AgentIdentity, MobId};
    use chrono::Utc;
    use uuid::Uuid;

    fn session_id() -> SessionId {
        SessionId::from_uuid(Uuid::new_v4())
    }

    /// Build a RosterAddEntry.
    fn make_add_entry(
        agent_identity: AgentIdentity,
        profile: ProfileName,
        runtime_mode: MobRuntimeMode,
        member_ref: MemberRef,
        labels: BTreeMap<String, String>,
    ) -> RosterAddEntry {
        RosterAddEntry {
            agent_identity: agent_identity.clone(),
            generation: Generation::INITIAL,
            fence_token: FenceToken::new(0),
            agent_runtime_id: AgentRuntimeId::initial(agent_identity),
            role: profile,
            runtime_mode,
            member_ref,
            peer_id: None,
            transport_public_key: None,
            direct_member_fence: None,
            labels,
            effective_profile_override: None,
            effective_model_override: None,
            spawned_by: None,
            fork_job: None,
            fork_source: None,
            fork_overlay: Default::default(),
            definition_wiring: crate::DefinitionWiring::Applies,
            approval_branch: None,
            dispatch_admission_lineage: false,
        }
    }

    /// Test helper: adds a member with no labels.
    fn add_member(
        roster: &mut Roster,
        agent_identity: AgentIdentity,
        profile: ProfileName,
        runtime_mode: MobRuntimeMode,
        member_ref: MemberRef,
    ) -> bool {
        roster.add(make_add_entry(
            agent_identity,
            profile,
            runtime_mode,
            member_ref,
            BTreeMap::new(),
        ))
    }

    fn make_event(cursor: u64, kind: MobEventKind) -> MobEvent {
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: MobId::from("test-mob"),
            kind,
        }
    }

    fn spawned_kind(
        agent_identity: &str,
        role: &str,
        runtime_mode: MobRuntimeMode,
        member_ref: MemberRef,
        labels: BTreeMap<String, String>,
    ) -> MobEventKind {
        let agent_identity = AgentIdentity::from(agent_identity);
        let mut event = crate::event::MemberSpawnedEvent::new(
            agent_identity.clone(),
            Generation::INITIAL,
            FenceToken::new(0),
            AgentRuntimeId::initial(agent_identity),
            ProfileName::from(role),
        )
        .with_bridge_member_ref(Some(member_ref));
        event.runtime_mode = runtime_mode;
        event.labels = labels;
        MobEventKind::MemberSpawned(event)
    }

    fn retired_kind(agent_identity: &str, role: &str) -> MobEventKind {
        MobEventKind::MemberRetired {
            agent_identity: AgentIdentity::from(agent_identity),
            generation: Generation::INITIAL,
            role: ProfileName::from(role),
            session_archived: false,
            facts: crate::event::MemberRetiredFacts::default(),
        }
    }

    #[test]
    fn test_roster_add_and_get() {
        let mut roster = Roster::new();
        let sid = session_id();
        add_member(
            &mut roster,
            AgentIdentity::from("agent-1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(sid.clone()),
        );
        assert_eq!(roster.len(), 1);
        let entry = roster.get(&AgentIdentity::from("agent-1")).unwrap();
        assert_eq!(entry.role.as_str(), "worker");
        assert_eq!(entry.bridge_session_id(), Some(&sid));
        assert!(entry.wired_to.is_empty());
    }

    #[test]
    fn test_roster_remove() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("agent-1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        add_member(
            &mut roster,
            AgentIdentity::from("agent-2"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        roster.remove(&AgentIdentity::from("agent-1"));

        assert_eq!(roster.len(), 1);
        assert!(roster.get(&AgentIdentity::from("agent-1")).is_none());
    }

    #[test]
    fn test_roster_remove_nonexistent_is_noop() {
        let mut roster = Roster::new();
        roster.remove(&AgentIdentity::from("nonexistent"));
        assert!(roster.is_empty());
    }

    /// A declaration's labels are followed key by key: a key the entry
    /// lacks is added, a key it holds under another value takes the
    /// declared one, and every other key stays, also one the declaration
    /// does not name. A declaration the entry agrees with changes nothing,
    /// and neither does one that names no label or one of an identity no
    /// member holds.
    #[test]
    fn follow_declared_labels_sets_the_declared_keys_and_keeps_the_rest() {
        fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect()
        }
        let mut roster = Roster::new();
        let scout = AgentIdentity::from("scout");
        roster.add(make_add_entry(
            scout.clone(),
            ProfileName::from("worker"),
            MobRuntimeMode::TurnDriven,
            MemberRef::from_bridge_session_id(session_id()),
            labels(&[
                ("group", "Research"),
                ("team", "Research"),
                ("built", "yes"),
            ]),
        ));

        assert!(
            !roster.follow_declared_labels(
                &scout,
                &labels(&[("group", "Research"), ("team", "Research")])
            ),
            "a declaration the entry agrees with changes nothing"
        );
        assert!(
            roster
                .follow_declared_labels(&scout, &labels(&[("group", "Field"), ("desk", "north")]))
        );
        assert_eq!(
            roster.get(&scout).map(|entry| entry.labels.clone()),
            Some(labels(&[
                ("built", "yes"),
                ("desk", "north"),
                ("group", "Field"),
                ("team", "Research"),
            ])),
            "the declared keys are set, the others stay"
        );
        assert!(
            !roster
                .follow_declared_labels(&scout, &labels(&[("group", "Field"), ("desk", "north")])),
            "a declaration followed once is agreed with"
        );
        assert!(
            !roster.follow_declared_labels(&scout, &BTreeMap::new()),
            "a declaration that names no label changes nothing"
        );
        assert!(
            !roster.follow_declared_labels(
                &AgentIdentity::from("absent"),
                &labels(&[("group", "Field")])
            ),
            "an identity no member holds has no entry to follow on"
        );
    }

    #[test]
    fn test_set_bridge_session_id_preserves_backend_member_ref_identity() {
        let mut roster = Roster::new();
        let old_sid = session_id();
        add_member(
            &mut roster,
            AgentIdentity::from("ext-1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::BackendPeer {
                peer_id: "peer-ext-1".to_string(),
                address: "https://backend.example.invalid/mesh/ext-1".to_string(),
                pubkey: [7u8; 32],
                bootstrap_token: None,
                session_id: Some(old_sid),
            },
        );

        let new_sid = session_id();
        assert!(roster.set_bridge_session_id(&AgentIdentity::from("ext-1"), new_sid.clone()));
        let entry = roster
            .get(&AgentIdentity::from("ext-1"))
            .expect("entry should remain present");
        match &entry.member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                session_id,
                ..
            } => {
                assert_eq!(peer_id, "peer-ext-1");
                assert_eq!(address, "https://backend.example.invalid/mesh/ext-1");
                assert_eq!(session_id.as_ref(), Some(&new_sid));
            }
            other => panic!("expected backend peer member ref, got {other:?}"),
        }
    }

    #[test]
    fn test_roster_by_profile() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("w1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        add_member(
            &mut roster,
            AgentIdentity::from("w2"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        add_member(
            &mut roster,
            AgentIdentity::from("lead"),
            ProfileName::from("orchestrator"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );

        let workers: Vec<_> = roster.by_profile(&ProfileName::from("worker")).collect();
        assert_eq!(workers.len(), 2);

        let orchestrators: Vec<_> = roster
            .by_profile(&ProfileName::from("orchestrator"))
            .collect();
        assert_eq!(orchestrators.len(), 1);
    }

    #[test]
    fn test_roster_list() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        add_member(
            &mut roster,
            AgentIdentity::from("b"),
            ProfileName::from("lead"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );

        let all: Vec<_> = roster.list().collect();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn test_roster_project_idempotent() {
        let sid = session_id();
        let events = vec![make_event(
            1,
            spawned_kind(
                "a",
                "worker",
                MobRuntimeMode::AutonomousHost,
                MemberRef::from_bridge_session_id(sid),
                BTreeMap::new(),
            ),
        )];
        let roster1 = Roster::project(&events);
        let roster2 = Roster::project(&events);
        assert_eq!(roster1.len(), roster2.len());
        assert_eq!(
            roster1.get(&AgentIdentity::from("a")).unwrap().role,
            roster2.get(&AgentIdentity::from("a")).unwrap().role,
        );
    }

    #[test]
    fn test_members_wired_batch_projects_bidirectional_edges() {
        let a = AgentIdentity::from("a");
        let b = AgentIdentity::from("b");
        let c = AgentIdentity::from("c");
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    a.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                spawned_kind(
                    b.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                3,
                spawned_kind(
                    c.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                4,
                MobEventKind::MembersWiredBatch {
                    edges: vec![
                        MemberWireEdge {
                            a: a.clone(),
                            b: b.clone(),
                        },
                        MemberWireEdge {
                            a: a.clone(),
                            b: c.clone(),
                        },
                    ],
                },
            ),
        ];

        let roster = Roster::project(&events);
        let a_entry = roster.get_by_identity(&a).expect("a projected");
        let b_entry = roster.get_by_identity(&b).expect("b projected");
        let c_entry = roster.get_by_identity(&c).expect("c projected");

        assert!(a_entry.wired_to.contains(&b));
        assert!(a_entry.wired_to.contains(&c));
        assert_eq!(a_entry.wired_to.len(), 2);
        assert!(b_entry.wired_to.contains(&a));
        assert!(c_entry.wired_to.contains(&a));
    }

    #[test]
    fn test_respawn_topology_abandoned_prunes_incident_topology_when_member_absent() {
        let abandoned = AgentIdentity::from("abandoned");
        let survivor = AgentIdentity::from("survivor");
        let pubkey = [9u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let abandoned_external_spec = TrustedPeerDescriptor::unsigned_with_pubkey(
            abandoned.as_str(),
            peer_id.to_string(),
            pubkey,
            "inproc://abandoned",
        )
        .expect("valid abandoned external peer spec");
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    abandoned.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                spawned_kind(
                    survivor.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(3, retired_kind(abandoned.as_str(), "worker")),
            // Model stale topology observations that land after terminal
            // membership removal but before the canonical abandonment marker.
            make_event(
                4,
                MobEventKind::MembersWired {
                    a: abandoned.clone(),
                    b: survivor.clone(),
                },
            ),
            make_event(
                5,
                MobEventKind::ExternalPeerWired {
                    local: survivor.clone(),
                    spec: abandoned_external_spec,
                },
            ),
            make_event(
                6,
                MobEventKind::RespawnTopologyAbandoned {
                    agent_identity: abandoned.clone(),
                    generation: Generation::INITIAL,
                    agent_runtime_id: Some(AgentRuntimeId::initial(abandoned.clone())),
                    fence_token: Some(FenceToken::new(0)),
                },
            ),
        ];

        let roster = Roster::project(&events);
        let survivor_entry = roster
            .get_by_identity(&survivor)
            .expect("survivor remains projected");
        assert!(!survivor_entry.wired_to.contains(&abandoned));
        assert!(!survivor_entry.external_peer_specs.contains_key(&abandoned));
    }

    #[test]
    fn test_respawn_topology_abandoned_retains_graph_when_successor_is_present() {
        let respawned = AgentIdentity::from("respawned");
        let peer = AgentIdentity::from("peer");
        let external = AgentIdentity::from("remote-mob/worker/external");
        let replacement_generation = Generation::new(1);
        let mut replacement = match spawned_kind(
            respawned.as_str(),
            "worker",
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            BTreeMap::new(),
        ) {
            MobEventKind::MemberSpawned(event) => event,
            _ => unreachable!("spawned_kind always returns MemberSpawned"),
        };
        replacement.generation = replacement_generation;
        replacement.fence_token = FenceToken::new(11);
        replacement.agent_runtime_id =
            AgentRuntimeId::new(respawned.clone(), replacement_generation);
        let pubkey = [10u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let external_spec = TrustedPeerDescriptor::unsigned_with_pubkey(
            external.as_str(),
            peer_id.to_string(),
            pubkey,
            "inproc://remote-mob/worker/external",
        )
        .expect("valid external peer spec");
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    respawned.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                spawned_kind(
                    peer.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(3, retired_kind(respawned.as_str(), "worker")),
            make_event(4, MobEventKind::MemberSpawned(replacement)),
            make_event(
                5,
                MobEventKind::MembersWired {
                    a: respawned.clone(),
                    b: peer.clone(),
                },
            ),
            make_event(
                6,
                MobEventKind::ExternalPeerWired {
                    local: respawned.clone(),
                    spec: external_spec,
                },
            ),
            // Delayed terminal marker for generation zero must not erase the
            // replacement's projected graph.
            make_event(
                7,
                MobEventKind::RespawnTopologyAbandoned {
                    agent_identity: respawned.clone(),
                    generation: Generation::INITIAL,
                    agent_runtime_id: Some(AgentRuntimeId::initial(respawned.clone())),
                    fence_token: Some(FenceToken::new(0)),
                },
            ),
        ];

        let roster = Roster::project(&events);
        let replacement = roster
            .get_by_identity(&respawned)
            .expect("successor remains projected");
        let peer_entry = roster
            .get_by_identity(&peer)
            .expect("peer remains projected");
        assert_eq!(replacement.generation, replacement_generation);
        assert!(replacement.wired_to.contains(&peer));
        assert!(peer_entry.wired_to.contains(&respawned));
        assert!(replacement.wired_to.contains(&external));
        assert!(replacement.external_peer_specs.contains_key(&external));
    }

    #[test]
    fn test_project_skips_invalid_external_peer_wired_spec() {
        let local = AgentIdentity::from("local");
        let zero_pubkey_external = AgentIdentity::from("remote-mob/worker/zero");
        let mismatch_external = AgentIdentity::from("remote-mob/worker/mismatch");
        let zero_pubkey_spec = TrustedPeerDescriptor::test_only_unsigned_typed(
            zero_pubkey_external.as_str(),
            PeerId::new(),
            "inproc://remote-mob/worker/zero",
        )
        .expect("legacy invalid external peer spec should still decode");
        let mismatch_spec = TrustedPeerDescriptor::test_only_unsigned_typed(
            mismatch_external.as_str(),
            PeerId::new(),
            "inproc://remote-mob/worker/mismatch",
        )
        .expect("legacy invalid external peer spec should still decode")
        .with_pubkey([8u8; 32]);
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    local.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                MobEventKind::ExternalPeerWired {
                    local: local.clone(),
                    spec: zero_pubkey_spec,
                },
            ),
            make_event(
                3,
                MobEventKind::ExternalPeerWired {
                    local: local.clone(),
                    spec: mismatch_spec,
                },
            ),
        ];

        let roster = Roster::project(&events);
        let entry = roster
            .get_by_identity(&local)
            .expect("local member should project");

        assert!(
            entry.external_peer_specs.is_empty(),
            "invalid external peer specs must not hydrate resume trust state"
        );
        assert!(
            !entry.wired_to.contains(&zero_pubkey_external),
            "zero-pubkey external peer specs must not project as wired edges"
        );
        assert!(
            !entry.wired_to.contains(&mismatch_external),
            "invalid external peer specs must not project as wired edges"
        );
    }

    #[test]
    fn test_project_accepts_valid_external_peer_wired_spec() {
        let local = AgentIdentity::from("local");
        let external = AgentIdentity::from("remote-mob/worker/agent-b");
        let pubkey = [8u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let spec = TrustedPeerDescriptor::unsigned_with_pubkey(
            external.as_str(),
            peer_id.to_string(),
            pubkey,
            "inproc://remote-mob/worker/agent-b",
        )
        .expect("valid external peer spec");
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    local.as_str(),
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                MobEventKind::ExternalPeerWired {
                    local: local.clone(),
                    spec,
                },
            ),
        ];

        let roster = Roster::project(&events);
        let entry = roster
            .get_by_identity(&local)
            .expect("local member should project");

        assert!(entry.external_peer_specs.contains_key(&external));
        assert!(entry.wired_to.contains(&external));
    }

    #[test]
    fn test_roster_serde_entry_roundtrip() {
        let entry = RosterEntry {
            agent_identity: AgentIdentity::from("test"),
            generation: Generation::INITIAL,
            fence_token: FenceToken::new(0),
            agent_runtime_id: AgentRuntimeId::initial(AgentIdentity::from("test")),
            role: ProfileName::from("worker"),
            member_ref: MemberRef::from_bridge_session_id(session_id()),
            runtime_mode: MobRuntimeMode::AutonomousHost,
            peer_id: None,
            transport_public_key: None,
            wired_to: {
                let mut s = BTreeSet::new();
                s.insert(AgentIdentity::from("peer-1"));
                s
            },
            external_peer_specs: BTreeMap::new(),
            labels: BTreeMap::new(),
            kickoff: None,
            effective_profile_override: None,
            effective_model_override: None,
            spawned_by: None,
            fork_job: None,
            fork_source: None,
            fork_overlay: Default::default(),
            definition_wiring: crate::DefinitionWiring::Applies,
            approval_branch: None,
            dispatch_admission_lineage: false,
            direct_member_fence: None,
        };
        let json = serde_json::to_string(&entry).unwrap();
        let parsed: RosterEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.agent_identity, entry.agent_identity);
        assert_eq!(parsed.wired_to.len(), 1);

        // An entry the definition's wiring rules apply to keeps the
        // pre-existing serialized shape, and an entry serialized before the
        // field existed reads `applies`; an exempt entry round-trips.
        assert!(
            !json.contains("definition_wiring"),
            "the default is omitted: {json}"
        );
        assert_eq!(parsed.definition_wiring, crate::DefinitionWiring::Applies);
        let mut exempt = entry;
        exempt.definition_wiring = crate::DefinitionWiring::Exempt;
        let exempt_json = serde_json::to_value(&exempt).unwrap();
        assert_eq!(
            exempt_json["definition_wiring"],
            serde_json::json!("exempt")
        );
        let parsed: RosterEntry = serde_json::from_value(exempt_json).unwrap();
        assert_eq!(parsed.definition_wiring, crate::DefinitionWiring::Exempt);
    }

    #[test]
    fn test_bridge_session_id_via_entry_session_member() {
        let mut roster = Roster::new();
        let sid = session_id();
        add_member(
            &mut roster,
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(sid.clone()),
        );
        let entry = roster.get(&AgentIdentity::from("a")).unwrap();
        assert_eq!(entry.bridge_session_id(), Some(&sid));
        assert!(roster.find_by_bridge_session_id(&sid).is_some());
    }

    #[test]
    fn test_bridge_session_id_via_entry_backend_peer_with_bridge() {
        let mut roster = Roster::new();
        let sid = session_id();
        add_member(
            &mut roster,
            AgentIdentity::from("ext-1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::BackendPeer {
                peer_id: "peer-ext-1".to_string(),
                address: "https://backend.example.invalid/mesh/ext-1".to_string(),
                pubkey: [7u8; 32],
                bootstrap_token: None,
                session_id: Some(sid.clone()),
            },
        );
        let entry = roster.get(&AgentIdentity::from("ext-1")).unwrap();
        assert_eq!(entry.bridge_session_id(), Some(&sid));
    }

    #[test]
    fn test_bridge_session_id_via_entry_backend_peer_no_bridge() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("ext-2"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::BackendPeer {
                peer_id: "peer-ext-2".to_string(),
                address: "https://backend.example.invalid/mesh/ext-2".to_string(),
                pubkey: [7u8; 32],
                bootstrap_token: None,
                session_id: None,
            },
        );
        let entry = roster.get(&AgentIdentity::from("ext-2")).unwrap();
        assert_eq!(entry.bridge_session_id(), None);
    }

    /// A peer-only spawn proves no local session only until the generation
    /// is bound: a later journaled binding stays part of its history, also
    /// after a retirement start releases it.
    #[test]
    fn local_session_history_follows_the_journaled_binding() {
        let peer_only = MemberRef::BackendPeer {
            peer_id: "peer-ext-3".to_string(),
            address: "https://backend.example.invalid/mesh/ext-3".to_string(),
            pubkey: [9u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let spawned = make_event(
            1,
            spawned_kind(
                "ext-3",
                "worker",
                MobRuntimeMode::TurnDriven,
                peer_only,
                BTreeMap::new(),
            ),
        );
        let identity = AgentIdentity::from("ext-3");
        let never_bound = Roster::project(std::slice::from_ref(&spawned));
        assert_eq!(
            never_bound.get(&identity).map(RosterEntry::local_session),
            Some(MemberLocalSession::NeverBound)
        );

        let bound = session_id();
        let recovered = make_event(
            2,
            MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::new(
                    identity.clone(),
                    AgentRuntimeId::initial(identity.clone()),
                    bound.clone(),
                ),
            ),
        );
        // A retirement that releases the binding keeps the generation's
        // history: the member stays Bound, never NeverBound.
        let releasing = make_event(
            3,
            MobEventKind::MemberRetirementStarted {
                agent_identity: identity.clone(),
                agent_runtime_id: AgentRuntimeId::initial(identity.clone()),
                generation: Generation::INITIAL,
                role: ProfileName::from("worker"),
                releasing: Some(bound.clone()),
                session_id: Some(bound.clone()),
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
                rotation: None,
                cause: None,
            },
        );
        let roster = Roster::project(&[spawned.clone(), recovered.clone()]);
        assert_eq!(
            roster.get(&identity).map(RosterEntry::local_session),
            Some(MemberLocalSession::Bound(bound.clone()))
        );
        let released = Roster::project(&[spawned, recovered, releasing]);
        assert_eq!(
            released.get(&identity).map(RosterEntry::local_session),
            Some(MemberLocalSession::Bound(bound))
        );
    }

    #[test]
    fn test_find_by_bridge_session_id_not_found() {
        let roster = Roster::new();
        let sid = session_id();
        assert!(roster.find_by_bridge_session_id(&sid).is_none());
    }

    /// THE COLD ROWS OF A JOURNAL. The members a journal holds seated are
    /// the entries its events project, each with the facts of its seat row
    /// (identity, generation, role, labels, session), in the order of the
    /// identities. A retirement-started row marks exactly its member, and
    /// leaves the row in place: the journal cannot say whether that member
    /// is still retiring or has ended. The retired row removes the member.
    #[test]
    fn the_stored_members_of_a_journal_carry_the_retirement_the_journal_holds() {
        let kept = session_id();
        let leaving = session_id();
        let labels = BTreeMap::from([("team".to_string(), "blue".to_string())]);
        let seat = |name: &str, session: &SessionId, labels: BTreeMap<String, String>| {
            spawned_kind(
                name,
                "worker",
                MobRuntimeMode::TurnDriven,
                MemberRef::from_bridge_session_id(session.clone()),
                labels,
            )
        };
        let seated = vec![
            make_event(1, seat("kept", &kept, labels.clone())),
            make_event(2, seat("leaving", &leaving, BTreeMap::new())),
        ];
        let rows = Roster::stored_members(&seated, &[]);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].agent_identity, AgentIdentity::from("kept"));
        assert_eq!(rows[0].generation, Generation::INITIAL);
        assert_eq!(rows[0].role, ProfileName::from("worker"));
        assert_eq!(rows[0].labels, labels);
        assert_eq!(rows[0].spawned_by, None);
        assert_eq!(rows[0].fork_source, None);
        assert_eq!(rows[0].bridge_session_id, Some(kept.clone()));
        assert_eq!(rows[1].agent_identity, AgentIdentity::from("leaving"));
        assert_eq!(rows[1].bridge_session_id, Some(leaving.clone()));
        assert!(rows.iter().all(|row| !row.retirement_started), "{rows:?}");

        let mut retiring = seated;
        retiring.push(make_event(
            3,
            MobEventKind::MemberRetirementStarted {
                agent_identity: AgentIdentity::from("leaving"),
                agent_runtime_id: AgentRuntimeId::initial(AgentIdentity::from("leaving")),
                generation: Generation::INITIAL,
                role: ProfileName::from("worker"),
                releasing: None,
                session_id: Some(leaving),
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
                rotation: None,
                cause: None,
            },
        ));
        let rows = Roster::stored_members(&retiring, &[]);
        let started: Vec<(&str, bool)> = rows
            .iter()
            .map(|row| (row.agent_identity.as_str(), row.retirement_started))
            .collect();
        assert_eq!(started, vec![("kept", false), ("leaving", true)]);

        let mut retired = retiring;
        retired.push(make_event(4, retired_kind("leaving", "worker")));
        let rows = Roster::stored_members(&retired, &[]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].agent_identity, AgentIdentity::from("kept"));
        assert!(!rows[0].retirement_started);
    }

    #[test]
    fn retirement_replay_keeps_the_first_start_per_unsettled_generation() {
        let desk = AgentIdentity::from("desk");
        let started = |generation| MobEventKind::MemberRetirementStarted {
            agent_identity: desk.clone(),
            agent_runtime_id: AgentRuntimeId::new(desk.clone(), generation),
            generation,
            role: ProfileName::from("worker"),
            releasing: None,
            session_id: None,
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        let next = Generation::new(1);
        let events = vec![
            make_event(1, retired_kind("desk", "worker")),
            make_event(2, started(Generation::INITIAL)),
            make_event(3, started(next)),
            make_event(4, retired_kind("other", "worker")),
            make_event(5, started(next)),
        ];
        let replay = retirement_replay(&events);
        assert!(
            replay
                .completed
                .contains(&(desk.as_str(), Generation::INITIAL))
        );
        assert!(!replay.completed.contains(&(desk.as_str(), next)));
        assert_eq!(replay.pending_starts, BTreeSet::from([2]));
    }

    /// WHICH RETIREMENT A COLD ROW MARKS: the one a start would recover as
    /// pending, by the start's own pairing ([`pending_retirement_starts`]
    /// over the journal's last epoch): a retirement-started row of the
    /// member's identity and generation with no retired row of the same
    /// pair. A journal can hold one (identity, generation) pair twice (an
    /// epoch that reused a generation), so the mark is not "any such row
    /// of the journal":
    ///
    /// - a row before the last reset says nothing of the member seated
    ///   after it at the same generation;
    /// - a row whose retirement ended (its retired row is there) says
    ///   nothing of a member seated again at that generation;
    /// - a retirement that ended, with the member seated again at the next
    ///   generation, leaves the member seated now unmarked;
    /// - WHERE THE TWO READINGS DIFFER: a seat row of the same generation
    ///   AFTER a retirement-started row, with no retired row. A start
    ///   recovers that retirement as pending whatever seat row follows, so
    ///   the member is retiring after a load, and the cold row is marked.
    #[test]
    fn a_cold_row_marks_the_retirement_a_start_would_recover_as_pending() {
        let session = session_id();
        let desk = AgentIdentity::from("desk");
        let seat = || {
            spawned_kind(
                "desk",
                "worker",
                MobRuntimeMode::TurnDriven,
                MemberRef::from_bridge_session_id(session.clone()),
                BTreeMap::new(),
            )
        };
        let second = Generation::new(1);
        let seat_at_the_next_generation = || {
            let mut event = crate::event::MemberSpawnedEvent::new(
                desk.clone(),
                second,
                FenceToken::new(1),
                AgentRuntimeId::new(desk.clone(), second),
                ProfileName::from("worker"),
            )
            .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session_id())));
            event.runtime_mode = MobRuntimeMode::TurnDriven;
            MobEventKind::MemberSpawned(event)
        };
        let started = || MobEventKind::MemberRetirementStarted {
            agent_identity: desk.clone(),
            agent_runtime_id: AgentRuntimeId::initial(desk.clone()),
            generation: Generation::INITIAL,
            role: ProfileName::from("worker"),
            releasing: None,
            session_id: Some(session.clone()),
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        let journal = |kinds: Vec<MobEventKind>| -> Vec<MobEvent> {
            kinds
                .into_iter()
                .zip(1..)
                .map(|(kind, cursor)| make_event(cursor, kind))
                .collect()
        };
        let marks = |events: &[MobEvent]| -> Vec<(Generation, bool)> {
            Roster::stored_members(events, &[])
                .iter()
                .map(|row| (row.generation, row.retirement_started))
                .collect()
        };

        let after_a_reset = journal(vec![seat(), started(), MobEventKind::MobReset, seat()]);
        println!(
            "ROW a retirement started before the last reset: {:?}",
            marks(&after_a_reset)
        );
        assert_eq!(marks(&after_a_reset), vec![(Generation::INITIAL, false)]);

        let ended_and_seated_again = journal(vec![
            seat(),
            started(),
            retired_kind("desk", "worker"),
            seat(),
        ]);
        println!(
            "ROW a retirement that ended, the pair seated again: {:?}",
            marks(&ended_and_seated_again)
        );
        assert_eq!(
            marks(&ended_and_seated_again),
            vec![(Generation::INITIAL, false)]
        );
        assert!(pending_retirement_starts(&ended_and_seated_again).is_empty());

        let ended_and_seated_at_the_next_generation = journal(vec![
            seat(),
            started(),
            retired_kind("desk", "worker"),
            seat_at_the_next_generation(),
        ]);
        assert_eq!(
            marks(&ended_and_seated_at_the_next_generation),
            vec![(second, false)]
        );

        let seated_again_at_the_same_generation = journal(vec![seat(), started(), seat()]);
        println!(
            "ROW a seat row of the same generation after a started retirement: {:?}",
            marks(&seated_again_at_the_same_generation)
        );
        assert_eq!(
            marks(&seated_again_at_the_same_generation),
            vec![(Generation::INITIAL, true)],
            "a start recovers this retirement as pending, so the cold row is marked"
        );
        assert_eq!(
            pending_retirement_starts(&seated_again_at_the_same_generation),
            BTreeSet::from([1])
        );
    }

    /// One journal for the two phase gates of a cold read: `desk` seated
    /// with the label `team = blue`, its retirement started, then `tail`;
    /// and `desk`'s identity row, which holds `team = green` and records a
    /// label restamp as owed. Answers the cold row's `team` label and
    /// whether the row is marked as retiring.
    fn cold_reading_after(tail: Vec<MobEventKind>) -> (String, bool) {
        let session = session_id();
        let desk = AgentIdentity::from("desk");
        let row_labels = BTreeMap::from([("team".to_string(), "green".to_string())]);
        let seat = spawned_kind(
            "desk",
            "worker",
            MobRuntimeMode::TurnDriven,
            MemberRef::from_bridge_session_id(session.clone()),
            BTreeMap::from([("team".to_string(), "blue".to_string())]),
        );
        let started = MobEventKind::MemberRetirementStarted {
            agent_identity: desk.clone(),
            agent_runtime_id: AgentRuntimeId::initial(desk.clone()),
            generation: Generation::INITIAL,
            role: ProfileName::from("worker"),
            releasing: None,
            session_id: Some(session),
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        let events: Vec<MobEvent> = [seat, started]
            .into_iter()
            .chain(tail)
            .zip(1..)
            .map(|(kind, cursor)| make_event(cursor, kind))
            .collect();
        let label_rows = [(
            desk,
            crate::identity::SeatLabelRow {
                labels: &row_labels,
                label_restamp_owed: true,
                adopted_from_roster: false,
            },
        )];
        let rows = Roster::stored_members(&events, &label_rows);
        assert_eq!(rows.len(), 1, "{rows:?}");
        (
            rows[0].labels.get("team").cloned().unwrap_or_default(),
            rows[0].retirement_started,
        )
    }

    /// THE LABEL GATE OF A COLD READ, the start's own. A start lets a seat
    /// read its identity row's labels only in a running or stopped mob
    /// whose storage is not being finalized for a destroy. So a seat owed
    /// its restamp reads the identity row's label in a running and in a
    /// stopped mob, and the journal's in a completed mob and in a mob whose
    /// storage is being finalized, also where a later row moved the phase
    /// on: the gate reads the finalizing row itself.
    #[test]
    fn a_cold_read_follows_an_identity_rows_labels_only_where_a_start_does() {
        let labels = |tail: Vec<MobEventKind>| cold_reading_after(tail).0;
        let readings = [
            ("running", labels(vec![])),
            ("stopped", labels(vec![MobEventKind::MobStopped])),
            ("completed", labels(vec![MobEventKind::MobCompleted])),
            (
                "storage finalizing",
                labels(vec![MobEventKind::MobDestroyStorageFinalizing]),
            ),
            (
                "stopped after the finalizing row",
                labels(vec![
                    MobEventKind::MobDestroyStorageFinalizing,
                    MobEventKind::MobStopped,
                ]),
            ),
        ];
        println!("ROW the cold row's team label by phase: {readings:?}");
        let expected = ["green", "green", "blue", "blue", "blue"];
        for ((phase, label), expected) in readings.iter().zip(expected) {
            assert_eq!(label, expected, "{phase}: {readings:?}");
        }
    }

    /// THE RETIREMENT GATE OF A COLD READ, the start's own. A start
    /// recovers pending retirements in a running, stopped or completed
    /// mob, and recovers nothing for a mob whose storage is being finalized
    /// for a destroy. So a started retirement with no retired row marks its
    /// cold row in the first three and not in the last.
    #[test]
    fn a_cold_read_marks_a_pending_retirement_only_where_a_start_recovers_it() {
        let mark = |tail: Vec<MobEventKind>| cold_reading_after(tail).1;
        let readings = [
            ("running", mark(vec![])),
            ("stopped", mark(vec![MobEventKind::MobStopped])),
            ("completed", mark(vec![MobEventKind::MobCompleted])),
            (
                "storage finalizing",
                mark(vec![MobEventKind::MobDestroyStorageFinalizing]),
            ),
        ];
        println!("ROW the cold row's retirement mark by phase: {readings:?}");
        let expected = [true, true, true, false];
        for ((phase, marked), expected) in readings.iter().zip(expected) {
            assert_eq!(*marked, expected, "{phase}: {readings:?}");
        }
    }

    /// THE KICKOFF MARK OF A COLD ROW. The row says a kickoff is owed while
    /// the journal's last kickoff row of the seated incarnation is at
    /// pending or starting, and no longer once a later row records its
    /// outcome. A seat row of a later incarnation starts with none: the
    /// earlier incarnation's kickoff is not the later one's, and a kickoff
    /// row written after the later seat row is. A reset row (an older
    /// store's; no path writes it now) carries the member on under the next
    /// generation and leaves none either, as a start's replay of it does.
    #[test]
    fn a_cold_read_marks_a_kickoff_owed_until_a_row_records_its_outcome() {
        use MobMemberKickoffPhase as Phase;
        let desk = AgentIdentity::from("desk");
        let session = session_id();
        let kickoff = |phase: Phase| MobEventKind::MemberKickoffUpdated {
            member: desk.clone(),
            kickoff: MobMemberKickoffSnapshot {
                objective_id: None,
                phase,
                error: None,
                updated_at: std::time::UNIX_EPOCH,
            },
        };
        let first = |fence: u64| seat_row(&desk, Generation::INITIAL, fence, &session);
        let second = |fence: u64| seat_row(&desk, Generation::new(1), fence, &session);
        let reset = |fence: u64| MobEventKind::MemberReset {
            agent_identity: desk.clone(),
            previous_generation: Generation::INITIAL,
            new_generation: Generation::new(1),
            fence_token: FenceToken::new(fence),
            agent_runtime_id: AgentRuntimeId::new(desk.clone(), Generation::new(1)),
        };
        let mark = |kinds: Vec<MobEventKind>| {
            let events: Vec<MobEvent> = kinds
                .into_iter()
                .zip(1..)
                .map(|(kind, cursor)| make_event(cursor, kind))
                .collect();
            let rows = Roster::stored_members(&events, &[]);
            assert_eq!(rows.len(), 1, "{rows:?}");
            (rows[0].generation, rows[0].kickoff_owed)
        };
        let readings = [
            ("no kickoff row", mark(vec![first(1)])),
            ("pending", mark(vec![first(1), kickoff(Phase::Pending)])),
            (
                "starting",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                ]),
            ),
            (
                "started",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::Started),
                ]),
            ),
            (
                "callback pending",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::CallbackPending),
                ]),
            ),
            (
                "failed",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::Failed),
                ]),
            ),
            (
                "cancelled",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Cancelled),
                ]),
            ),
            (
                "pending, then a later incarnation's seat row",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    retired_kind("desk", "worker"),
                    second(2),
                ]),
            ),
            (
                "a later incarnation's seat row, then pending",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::Started),
                    retired_kind("desk", "worker"),
                    second(2),
                    kickoff(Phase::Pending),
                ]),
            ),
            // A reset row of an older store: a start's replay of it clears
            // every kickoff it held for the member, and the row carries the
            // member on under the next generation.
            (
                "pending, then a reset",
                mark(vec![first(1), kickoff(Phase::Pending), reset(2)]),
            ),
            (
                "starting, then a reset",
                mark(vec![
                    first(1),
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    reset(2),
                ]),
            ),
            (
                "a reset, then pending",
                mark(vec![first(1), reset(2), kickoff(Phase::Pending)]),
            ),
        ];
        println!("ROW the cold row's kickoff mark by journal: {readings:?}");
        let expected = [
            false, true, true, false, false, false, false, false, true, false, false, true,
        ];
        for ((journal, (_, owed)), expected) in readings.iter().zip(expected) {
            assert_eq!(*owed, expected, "{journal}: {readings:?}");
        }
        for after_a_later_seat_or_reset in 7..12 {
            assert_eq!(
                readings[after_a_later_seat_or_reset].1.0,
                Generation::new(1),
                "{readings:?}"
            );
        }
    }

    #[test]
    fn test_project_skips_member_spawned_without_bridge_member_ref() {
        // A `MemberSpawnedEvent::new(..)` with no bridge member ref must be
        // skipped (fail closed) rather than admitted with a fabricated
        // nil-UUID identity. `MemberSpawnedEvent::new` leaves
        // `bridge_member_ref = None`.
        let identity = AgentIdentity::from("no-ref");
        let events = vec![make_event(
            1,
            MobEventKind::MemberSpawned(crate::event::MemberSpawnedEvent::new(
                identity.clone(),
                Generation::INITIAL,
                FenceToken::new(1),
                AgentRuntimeId::initial(identity.clone()),
                ProfileName::from("worker"),
            )),
        )];
        let roster = Roster::project(&events);
        assert!(
            roster.is_empty(),
            "MemberSpawned without bridge_member_ref must not project a fabricated entry"
        );
        assert!(roster.get_by_identity(&identity).is_none());
        assert!(roster.is_index_coherent());
    }

    #[test]
    fn test_project_roster_owns_membership_not_lifecycle() {
        // The event roster is a pure membership projection: `MemberSpawned`
        // creates an entry and `MemberRetired` removes it entirely. Member
        // lifecycle (including `Retiring`) is machine-owned status projected
        // from `MobMachineState`; `RosterEntry` carries no lifecycle field
        // that could disagree with the machine.
        let sid = session_id();
        let spawned = make_event(
            1,
            spawned_kind(
                "a",
                "worker",
                MobRuntimeMode::AutonomousHost,
                MemberRef::from_bridge_session_id(sid),
                BTreeMap::new(),
            ),
        );
        let roster = Roster::project(std::slice::from_ref(&spawned));
        assert!(roster.get(&AgentIdentity::from("a")).is_some());

        let events = vec![spawned, make_event(2, retired_kind("a", "worker"))];
        let roster = Roster::project(&events);
        assert!(
            roster.get(&AgentIdentity::from("a")).is_none(),
            "MemberRetired must remove the entry entirely; there is no roster lifecycle state to park it in"
        );
    }

    #[test]
    fn test_roster_labels_populated_from_event() {
        let sid = session_id();
        let mut labels = BTreeMap::new();
        labels.insert("faction".to_string(), "north".to_string());
        labels.insert("tier".to_string(), "1".to_string());
        let events = vec![make_event(
            1,
            spawned_kind(
                "a",
                "worker",
                MobRuntimeMode::AutonomousHost,
                MemberRef::from_bridge_session_id(sid),
                labels.clone(),
            ),
        )];
        let roster = Roster::project(&events);
        let entry = roster.get(&AgentIdentity::from("a")).unwrap();
        assert_eq!(entry.labels, labels);
    }

    #[test]
    fn test_find_by_label_returns_active_member() {
        let mut roster = Roster::new();
        roster.add(make_add_entry(
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            {
                let mut m = BTreeMap::new();
                m.insert("faction".to_string(), "north".to_string());
                m
            },
        ));
        roster.add(make_add_entry(
            AgentIdentity::from("b"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            {
                let mut m = BTreeMap::new();
                m.insert("faction".to_string(), "south".to_string());
                m
            },
        ));
        let found = roster.find_by_label("faction", "north");
        assert!(found.is_some());
        assert_eq!(found.unwrap().agent_identity, AgentIdentity::from("a"));
    }

    #[test]
    fn test_find_all_by_label_returns_all_matching() {
        let mut roster = Roster::new();
        roster.add(make_add_entry(
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            {
                let mut m = BTreeMap::new();
                m.insert("tier".to_string(), "1".to_string());
                m
            },
        ));
        roster.add(make_add_entry(
            AgentIdentity::from("b"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            {
                let mut m = BTreeMap::new();
                m.insert("tier".to_string(), "1".to_string());
                m
            },
        ));
        roster.add(make_add_entry(
            AgentIdentity::from("c"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
            {
                let mut m = BTreeMap::new();
                m.insert("tier".to_string(), "2".to_string());
                m
            },
        ));
        let found: Vec<_> = roster.find_all_by_label("tier", "1").collect();
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn test_roster_entry_roundtrip_json() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        let entry = roster.get(&AgentIdentity::from("a")).unwrap();
        let json = serde_json::to_string(entry).unwrap();
        let parsed: RosterEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.agent_identity, AgentIdentity::from("a"));
        assert_eq!(parsed.generation, Generation::INITIAL);
        assert_eq!(parsed.role.as_str(), "worker");
        assert!(parsed.labels.is_empty());
    }

    // --- Index coherence tests ---

    #[test]
    fn test_index_coherent_after_add_and_remove() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("a"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        add_member(
            &mut roster,
            AgentIdentity::from("b"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        assert!(roster.is_index_coherent());

        roster.remove(&AgentIdentity::from("a"));
        assert!(roster.is_index_coherent());
        assert!(roster.get(&AgentIdentity::from("a")).is_none());
        assert!(roster.get_by_identity(&AgentIdentity::from("a")).is_none());
    }

    #[test]
    fn test_index_coherent_after_event_projection() {
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    "x",
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(
                2,
                spawned_kind(
                    "y",
                    "lead",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
        ];
        let roster = Roster::project(&events);
        assert!(roster.is_index_coherent());
        assert_eq!(roster.len(), 2);

        // Verify dual-index access
        let by_mid = roster.get(&AgentIdentity::from("x")).unwrap();
        let by_id = roster.get_by_identity(&AgentIdentity::from("x")).unwrap();
        assert_eq!(by_mid.agent_identity, by_id.agent_identity);
    }

    #[test]
    fn test_index_coherent_after_identity_native_events() {
        let identity = AgentIdentity::from("researcher");
        let events = vec![make_event(
            1,
            MobEventKind::MemberSpawned(
                crate::event::MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    AgentRuntimeId::initial(identity.clone()),
                    ProfileName::from("research"),
                )
                .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session_id()))),
            ),
        )];
        let roster = Roster::project(&events);
        assert!(roster.is_index_coherent());
        assert_eq!(roster.len(), 1);

        let entry = roster.get_by_identity(&identity).unwrap();
        assert_eq!(entry.generation, Generation::INITIAL);
        assert_eq!(entry.fence_token, FenceToken::new(1));
    }

    #[test]
    fn test_member_reset_updates_generation() {
        let identity = AgentIdentity::from("worker-1");
        let events = vec![
            make_event(
                1,
                MobEventKind::MemberSpawned(
                    crate::event::MemberSpawnedEvent::new(
                        identity.clone(),
                        Generation::INITIAL,
                        FenceToken::new(1),
                        AgentRuntimeId::initial(identity.clone()),
                        ProfileName::from("worker"),
                    )
                    .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session_id()))),
                ),
            ),
            make_event(
                2,
                MobEventKind::MemberReset {
                    agent_identity: identity.clone(),
                    previous_generation: Generation::INITIAL,
                    new_generation: Generation::new(1),
                    fence_token: FenceToken::new(2),
                    agent_runtime_id: AgentRuntimeId::new(identity.clone(), Generation::new(1)),
                },
            ),
        ];
        let roster = Roster::project(&events);
        assert!(roster.is_index_coherent());
        let entry = roster.get_by_identity(&identity).unwrap();
        assert_eq!(entry.generation, Generation::new(1));
        assert_eq!(entry.fence_token, FenceToken::new(2));
    }

    #[test]
    fn test_resolve_identity_returns_correct_mapping() {
        let mut roster = Roster::new();
        add_member(
            &mut roster,
            AgentIdentity::from("mid-1"),
            ProfileName::from("worker"),
            MobRuntimeMode::AutonomousHost,
            MemberRef::from_bridge_session_id(session_id()),
        );
        assert_eq!(
            roster.resolve_identity(&AgentIdentity::from("mid-1")),
            Some(&AgentIdentity::from("mid-1"))
        );
        assert_eq!(
            roster.resolve_identity(&AgentIdentity::from("nonexistent")),
            None
        );
    }

    #[test]
    fn test_mob_reset_clears_both_indices() {
        let events = vec![
            make_event(
                1,
                spawned_kind(
                    "a",
                    "worker",
                    MobRuntimeMode::AutonomousHost,
                    MemberRef::from_bridge_session_id(session_id()),
                    BTreeMap::new(),
                ),
            ),
            make_event(2, MobEventKind::MobReset),
        ];
        let roster = Roster::project(&events);
        assert!(roster.is_empty());
        assert!(roster.is_index_coherent());
        assert!(roster.resolve_identity(&AgentIdentity::from("a")).is_none());
    }

    /// An unborn seat's row of `generation` on `session`, carrying `inputs`.
    fn unborn_seat_kind(
        identity: &AgentIdentity,
        generation: Generation,
        session: &SessionId,
        inputs: Option<crate::runtime::SeatBuildInputs>,
    ) -> MobEventKind {
        MobEventKind::MemberSpawned(
            crate::event::MemberSpawnedEvent::new(
                identity.clone(),
                generation,
                FenceToken::new(generation.get()),
                AgentRuntimeId::new(identity.clone(), generation),
                ProfileName::from("worker"),
            )
            .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session.clone())))
            .with_seat_session_unborn(true)
            .with_seat_build_inputs(inputs),
        )
    }

    fn instructions(text: &str) -> crate::runtime::SeatBuildInputs {
        crate::runtime::SeatBuildInputs {
            additional_instructions: Some(vec![text.to_string()]),
            ..Default::default()
        }
    }

    /// What an unborn seat session carries to its first build is the
    /// session's: its member's retirement before the first build keeps the
    /// journaled inputs (and drops the process-local ones, which were the
    /// retired member's), a later seat of the same never-born session
    /// overlays what its own spec names, and the born row removes them.
    #[test]
    fn a_seat_build_belongs_to_its_unborn_session_until_the_born_row() {
        let identity = AgentIdentity::from("seated");
        let session = session_id();
        let first = crate::runtime::SeatBuildInputs {
            system_prompt_override: Some(crate::runtime::SpawnSystemPromptOverride::Replace(
                "You keep the north desk.".to_string(),
            )),
            ..instructions("first")
        };
        let mut roster = Roster::project(&[make_event(
            1,
            unborn_seat_kind(
                &identity,
                Generation::INITIAL,
                &session,
                Some(first.clone()),
            ),
        )]);
        roster.retain_seat_local_build_inputs(
            &session,
            crate::runtime::SeatLocalBuildInputs {
                shell_env: Some(std::collections::HashMap::from([(
                    "DESK".to_string(),
                    "north".to_string(),
                )])),
                ..Default::default()
            },
        );
        let build = roster.seat_build(&identity).expect("the seat's build");
        assert_eq!(build.inputs, first);
        assert!(build.local.shell_env.is_some());

        roster.apply(&make_event(
            2,
            MobEventKind::MemberRetired {
                agent_identity: identity.clone(),
                generation: Generation::INITIAL,
                role: ProfileName::from("worker"),
                session_archived: false,
                facts: crate::event::MemberRetiredFacts::default(),
            },
        ));
        assert!(
            roster.seat_build(&identity).is_none(),
            "no member, no build"
        );

        let next = Generation::new(Generation::INITIAL.get() + 1);
        roster.apply(&make_event(
            3,
            unborn_seat_kind(&identity, next, &session, Some(instructions("second"))),
        ));
        let build = roster.seat_build(&identity).expect("the re-seat's build");
        assert_eq!(
            build.inputs.additional_instructions,
            Some(vec!["second".to_string()]),
            "the re-seat's spec names its instructions"
        );
        assert_eq!(
            build.inputs.system_prompt_override, first.system_prompt_override,
            "the first seat's prompt stays: the re-seat's spec names none"
        );
        assert!(
            build.local.is_empty(),
            "the retired member's process-local inputs went with it"
        );

        roster.apply(&make_event(
            4,
            MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::seat_session_born(
                    identity.clone(),
                    AgentRuntimeId::new(identity.clone(), next),
                    session.clone(),
                ),
            ),
        ));
        assert!(
            roster.seat_build(&identity).is_none(),
            "the born row removes what the first build applied"
        );
    }

    /// A session's endpoint counts as recorded when a spawn row carries it,
    /// and, for an older journal whose spawn row does not, when the
    /// retirement row of its runtime carries it.
    #[test]
    fn a_session_endpoint_is_recorded_by_its_spawn_or_its_retirement_row() {
        let pubkey = [9u8; 32];
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "mob/worker/w",
            PeerId::from_ed25519_pubkey(&pubkey).to_string(),
            pubkey,
            "inproc://mob/worker/w",
        )
        .expect("a valid endpoint");
        let (spawned, retired, unrecorded) = (session_id(), session_id(), session_id());
        let spawn_with_endpoint = MobEventKind::MemberSpawned(
            crate::event::MemberSpawnedEvent::new(
                AgentIdentity::from("spawned"),
                Generation::INITIAL,
                FenceToken::new(0),
                AgentRuntimeId::initial(AgentIdentity::from("spawned")),
                ProfileName::from("worker"),
            )
            .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(spawned.clone())))
            .with_member_peer_endpoint(Some(endpoint.clone())),
        );
        let mut retirement = MobEventKind::MemberRetirementStarted {
            agent_identity: AgentIdentity::from("retired"),
            agent_runtime_id: AgentRuntimeId::initial(AgentIdentity::from("retired")),
            generation: Generation::INITIAL,
            role: ProfileName::from("worker"),
            releasing: Some(retired.clone()),
            session_id: Some(retired.clone()),
            retiring_peer_endpoint: None,
            preserve_machine_topology: false,
            rotation: None,
            cause: None,
        };
        retirement
            .set_retiring_peer_endpoint(endpoint)
            .expect("a retirement row carries the retiring endpoint");
        let roster = Roster::project(&[
            make_event(1, spawn_with_endpoint),
            make_event(
                2,
                spawned_kind(
                    "retired",
                    "worker",
                    MobRuntimeMode::TurnDriven,
                    MemberRef::from_bridge_session_id(retired.clone()),
                    BTreeMap::new(),
                ),
            ),
            make_event(3, retirement),
            make_event(
                4,
                spawned_kind(
                    "unrecorded",
                    "worker",
                    MobRuntimeMode::TurnDriven,
                    MemberRef::from_bridge_session_id(unrecorded.clone()),
                    BTreeMap::new(),
                ),
            ),
        ]);
        assert!(roster.session_endpoint_recorded(&spawned));
        assert!(roster.session_endpoint_recorded(&retired));
        assert!(!roster.session_endpoint_recorded(&unrecorded));
    }

    /// A live spawn records its durable row's projections besides the entry
    /// when the row is appended (`record_spawn_row`) and adds the entry at
    /// its membership commit: its incarnation then reads the continuity and
    /// the recorded endpoint a replay of the row reads, and no continuity
    /// before the entry holds it.
    ///
    /// RED: record only the row's creation at the append, as the live path
    /// did: the live roster reads no continuity for the spawned incarnation,
    /// so a same-session successor of a spawned member is refused, and no
    /// recorded endpoint for its session.
    #[test]
    fn a_live_spawn_reads_what_a_replay_of_its_row_reads() {
        let identity = AgentIdentity::from("spawned");
        let session = session_id();
        let pubkey = [7u8; 32];
        let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "mob/worker/spawned",
            PeerId::from_ed25519_pubkey(&pubkey).to_string(),
            pubkey,
            "inproc://mob/worker/spawned",
        )
        .expect("a valid endpoint");
        let mut spawned = crate::event::MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(0),
            AgentRuntimeId::initial(identity.clone()),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session.clone())))
        .with_member_peer_endpoint(Some(endpoint));
        spawned.continuity_intent = crate::runtime::SpawnContinuityIntent::DurableIdentity {
            continuity_key: identity.to_string(),
        };
        let row = make_event(1, MobEventKind::MemberSpawned(spawned));
        let replayed = Roster::project(std::slice::from_ref(&row));
        assert!(replayed.spawn_continuity_intent(&identity).is_some());

        let mut live = Roster::new();
        assert!(live.record_spawn_row(&row).is_some(), "a spawn row records");
        assert!(
            live.spawn_continuity_intent(&identity).is_none(),
            "no incarnation reads the row's continuity before its entry is added"
        );
        assert!(add_member(
            &mut live,
            identity.clone(),
            ProfileName::from("worker"),
            MobRuntimeMode::TurnDriven,
            MemberRef::from_bridge_session_id(session.clone()),
        ));
        assert_eq!(
            live.spawn_continuity_intent(&identity),
            replayed.spawn_continuity_intent(&identity),
            "the spawned incarnation reads the continuity its replay reads"
        );
        assert!(
            live.session_endpoint_recorded(&session),
            "the live roster knows the row recorded the session's endpoint"
        );
    }

    /// A spawn row of `identity`'s member at `generation` on `session`,
    /// with no label.
    fn seat_row(
        identity: &AgentIdentity,
        generation: Generation,
        fence: u64,
        session: &SessionId,
    ) -> MobEventKind {
        let mut event = crate::event::MemberSpawnedEvent::new(
            identity.clone(),
            generation,
            FenceToken::new(fence),
            AgentRuntimeId::new(identity.clone(), generation),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session.clone())));
        event.runtime_mode = MobRuntimeMode::TurnDriven;
        MobEventKind::MemberSpawned(event)
    }

    /// The binding row an entry into store custody writes for the member it
    /// found at `generation` on `session` (an adoption's, or an import's
    /// that binds a record in place).
    fn store_custody_binding_row(
        identity: &AgentIdentity,
        generation: Generation,
        session: &SessionId,
    ) -> MobEventKind {
        MobEventKind::MemberSessionBindingRecovered(
            crate::event::MemberSessionBindingRecoveredEvent::identity_entry_adopted(
                identity.clone(),
                AgentRuntimeId::new(identity.clone(), generation),
                session.clone(),
                None,
                crate::runtime::IdentityEntryOrigin::Created,
            ),
        )
    }

    /// The fold keeps the mark of the seat an adoption found across a
    /// retirement row of an earlier generation of the identity: a delayed
    /// completion for an older incarnation never touches a newer one. The
    /// member's own retirement lets the mark go, with its seat row.
    #[test]
    fn a_retirement_of_an_earlier_generation_keeps_the_mark_of_the_seat_an_adoption_found() {
        let identity = AgentIdentity::from("listed");
        let second = Generation::new(1);
        let session = session_id();
        let retired = |generation: Generation| MobEventKind::MemberRetired {
            agent_identity: identity.clone(),
            generation,
            role: ProfileName::from("worker"),
            session_archived: false,
            facts: crate::event::MemberRetiredFacts::default(),
        };
        let mut events = vec![
            make_event(1, seat_row(&identity, Generation::INITIAL, 0, &session)),
            make_event(2, seat_row(&identity, second, 1, &session)),
            make_event(3, store_custody_binding_row(&identity, second, &session)),
        ];
        assert!(
            Roster::project(&events).seat_is_as_adopted(&identity),
            "the adoption's binding row marks the seat it found"
        );
        // The earlier incarnation's retirement, folded late.
        events.push(make_event(4, retired(Generation::INITIAL)));
        assert!(
            Roster::project(&events).seat_is_as_adopted(&identity),
            "a retirement of an earlier generation leaves the mark"
        );
        // The member's own retirement.
        events.push(make_event(5, retired(second)));
        assert!(
            !Roster::project(&events).seat_is_as_adopted(&identity),
            "the member's own retirement lets the mark go"
        );
    }

    /// A binding row with the Created origin marks the seat it found,
    /// whichever entry into store custody wrote it. An adoption's row marks
    /// the seat the adoption found; the member's next seat row lets the
    /// mark go; and an import that binds a record in place to the member
    /// writes the same binding row, so the seat it found is marked again,
    /// though that seat row is later than the adoption. The readers of the
    /// mark read the seat's labels from the record only when the record
    /// says an adoption from a roster spec wrote it.
    #[test]
    fn a_binding_row_with_the_created_origin_marks_the_seat_it_found_whatever_wrote_it() {
        let identity = AgentIdentity::from("listed");
        let second = Generation::new(1);
        let session = session_id();
        let mut events = vec![
            make_event(1, seat_row(&identity, Generation::INITIAL, 0, &session)),
            make_event(
                2,
                store_custody_binding_row(&identity, Generation::INITIAL, &session),
            ),
        ];
        assert!(Roster::project(&events).seat_is_as_adopted(&identity));
        events.push(make_event(3, seat_row(&identity, second, 1, &session)));
        assert!(
            !Roster::project(&events).seat_is_as_adopted(&identity),
            "the member's next seat row lets the mark go"
        );
        events.push(make_event(
            4,
            store_custody_binding_row(&identity, second, &session),
        ));
        assert!(
            Roster::project(&events).seat_is_as_adopted(&identity),
            "an import's binding row marks the seat it found"
        );
    }
}
