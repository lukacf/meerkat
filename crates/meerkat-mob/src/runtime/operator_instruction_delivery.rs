//! Operator-instruction delivery: the shell around MobMachine's
//! operator-instruction region.
//!
//! MobMachine owns every lifecycle fact (the records, the generation, each
//! member's owed, recorded and blocked facts); this module realizes what it
//! authorizes and reads what it holds:
//!
//! - the bodies of the Active records, by digest, rebuilt from the journal;
//! - a member's snapshot at the machine's generation (the shared records and
//!   the member-targeted records that name the member, each Active for the
//!   member when its target selects the member);
//! - the snapshot a member's new session carries at birth;
//! - the delivery owner, which asks the machine to prepare each owed
//!   member's delivery and records it in the member's session: through the
//!   session's actor while it is live, store-only while it is dormant, never
//!   waking or materializing the member. Live and dormant deliveries run in
//!   separate bounded lanes, so a live session that holds its turn boundary
//!   never stalls the dormant fan-out. A placed member's session is on its
//!   member host, which records the snapshot there
//!   (`runtime::placed_member_instruction`), in a third lane. A member that
//!   is not loaded and whose session is not there to take the record (one
//!   seated on a conversation that stays archived until its wake) is asked
//!   once: only its wake changes that answer, and the record is tried again
//!   at the wake (by the wake's own step where a delivery causes the wake,
//!   and by this owner at once when the member is Live), so it waits for the
//!   wake and not for a timer;
//! - the status read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use futures::FutureExt as _;
use futures::stream::{FuturesUnordered, StreamExt};
use meerkat_core::service::{SessionInstructionError, SessionInstructionRead};
use meerkat_core::time_compat::{Duration, Instant};
use meerkat_core::types::SessionId;
use meerkat_core::{
    InstructionContentDigest, InstructionRevision, InstructionSetErrorCode, InstructionSlot,
    InstructionTargetRecord, InstructionTargetRecordSlot, InstructionWriteError,
};

use super::handle::MobHandle;
use super::placed_member_instruction::{
    PlacedInstructionFailure, PlacedMemberInstructionRoute, record_placed_member_instruction_target,
};
use super::state::MobCommand;
use crate::error::MobError;
use crate::event::{MobEvent, MobEventKind};
use crate::ids::{AgentIdentity, MobId, ProfileName};
use crate::machines::mob_machine as mob_dsl;
use crate::operator_instruction::{
    MemberInstructionBlockReason, MemberInstructionDelivery, MemberInstructionDeliveryState,
    MemberInstructionDeliveryStatus, MemberInstructionEffectiveRead,
    MemberInstructionEffectiveSlot, MemberInstructionPendingReason, MemberInstructionResidency,
    MemberInstructionSlotState, MemberInstructionSlotStatus, MemberInstructionSlotView,
    MemberInstructionStatus, OPERATOR_INSTRUCTION_STATUS_DEFAULT_LIMIT,
    OPERATOR_INSTRUCTION_STATUS_MAX_LIMIT, OperatorInstructionError, OperatorInstructionReceipt,
    OperatorInstructionRecordStatus, OperatorInstructionStatusPage, OperatorInstructionStatusQuery,
    OperatorInstructionTarget, OperatorInstructionWrite,
};
#[cfg(target_arch = "wasm32")]
use crate::tokio;

/// The default bound on concurrent dormant (store-only) deliveries
/// ([`super::MobBuilder::with_member_instruction_delivery_concurrency`]).
pub(crate) const DEFAULT_DORMANT_DELIVERY_CONCURRENCY: usize = 16;
/// The bound on concurrent deliveries through live member sessions. Each one
/// waits for its session's turn boundary, so the lane is separate from the
/// dormant one.
const LIVE_DELIVERY_CONCURRENCY: usize = 16;
/// The bound on concurrent deliveries to placed members. Each one is a
/// supervisor bridge round trip to the member's host, so a slow host never
/// stalls the local lanes.
const PLACED_DELIVERY_CONCURRENCY: usize = 16;
const FIRST_RETRY_DELAY: Duration = Duration::from_millis(200);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const SCAN_DEBOUNCE: Duration = Duration::from_millis(20);

// ---------------------------------------------------------------------------
// Bodies
// ---------------------------------------------------------------------------

/// Where the Active body of one record is.
#[derive(Debug, Clone)]
enum RecordBody {
    /// In memory: the body of a shared record (targeted at every member or
    /// at a profile), which many members' snapshots carry.
    Held(Arc<str>),
    /// In the journal row at this cursor: the body of a member-targeted
    /// record, read when the one member it names gets its snapshot. The mob
    /// holds one such record per member that has one, so it keeps where
    /// each body is, never the bodies.
    Journaled(u64),
}

/// The bodies of the mob's Active records, by record slot: content the
/// journal keeps for replay and delivery. A shared record's body is held; a
/// member-targeted record's body stays in its journal row and is read for
/// its member's snapshot. MobMachine holds every record's digest; this store
/// holds no lifecycle fact, and a body is used only at the digest the
/// machine holds for its slot.
#[derive(Debug, Clone, Default)]
pub(crate) struct OperatorInstructionBodies {
    by_slot: BTreeMap<String, (String, RecordBody)>,
}

impl OperatorInstructionBodies {
    /// The bodies the committed records of the journal's last reset epoch
    /// carry (a reset clears the records).
    pub(crate) fn from_events(events: &[MobEvent]) -> Self {
        let epoch_start = events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |position| position + 1);
        let mut bodies = Self::default();
        for event in &events[epoch_start..] {
            if let MobEventKind::OperatorInstructionCommitted(committed) = &event.kind {
                match (&committed.content_sha256, committed.body()) {
                    (Some(digest), Some(body))
                        if committed.effect == meerkat_core::InstructionEffect::Active =>
                    {
                        bodies.record_active(
                            &committed.slot.machine_key(),
                            digest,
                            body,
                            &committed.target,
                            event.cursor,
                        );
                    }
                    _ => bodies.record_revoked(&committed.slot.machine_key()),
                }
            }
        }
        bodies
    }

    /// Follow a committed Active record of `key`, journaled at `cursor`: a
    /// shared record's body is held, a member-targeted record's located.
    pub(crate) fn record_active(
        &mut self,
        key: &str,
        digest: &InstructionContentDigest,
        body: &str,
        target: &OperatorInstructionTarget,
        cursor: u64,
    ) {
        let body = match target {
            OperatorInstructionTarget::Member { .. } => RecordBody::Journaled(cursor),
            OperatorInstructionTarget::Mob | OperatorInstructionTarget::Profile { .. } => {
                RecordBody::Held(Arc::from(body))
            }
        };
        self.by_slot
            .insert(key.to_owned(), (digest.as_str().to_owned(), body));
    }

    /// Follow a committed revoke of `key`: an Absent record keeps no body.
    pub(crate) fn record_revoked(&mut self, key: &str) {
        self.by_slot.remove(key);
    }

    /// Drop what a slot `state` no longer records left behind (a reset
    /// clears the records). It scans only when something is left over.
    pub(crate) fn retain_recorded(&mut self, state: &mob_dsl::MobMachineState) {
        if self.by_slot.len() > state.operator_instruction_revision.len() {
            self.by_slot
                .retain(|key, _| state.operator_instruction_revision.contains_key(key));
        }
    }

    /// The body of the record of `key` at `digest`: a held body, or a
    /// located one read from `journal`, the mob's events in cursor order
    /// (a restore at a start has them; a delivery resolves its member's
    /// bodies first, see [`Self::member_journal_reads`]).
    fn body<'a>(
        &'a self,
        key: &str,
        digest: &str,
        journal: Option<&'a [MobEvent]>,
    ) -> Option<&'a str> {
        let (recorded_digest, body) = self.by_slot.get(key)?;
        if recorded_digest != digest {
            return None;
        }
        match body {
            RecordBody::Held(body) => Some(body.as_ref()),
            RecordBody::Journaled(cursor) => {
                let journal = journal?;
                let event = journal
                    .binary_search_by_key(cursor, |event| event.cursor)
                    .ok()
                    .and_then(|index| journal.get(index))
                    .or_else(|| journal.iter().find(|event| event.cursor == *cursor))?;
                journaled_body(event, key, digest)
            }
        }
    }

    /// The journal rows `agent_identity`'s snapshot needs read: for each
    /// Active member-targeted record whose body this store locates and
    /// that names the member, or names its fork lineage root
    /// (`lineage_root`, see [`member_lineage_root`]) and was written for
    /// that member and its forks, the slot key, the digest and the row's
    /// cursor. A member holds few records of its own and of its root's,
    /// whatever the mob holds.
    pub(crate) fn member_journal_reads(
        &self,
        state: &mob_dsl::MobMachineState,
        agent_identity: &AgentIdentity,
        lineage_root: Option<&AgentIdentity>,
    ) -> Vec<(String, String, u64)> {
        let mut reads = Vec::new();
        for (key, member) in &state.operator_instruction_target_member {
            let names_member = member.0.as_str() == agent_identity.as_str();
            let names_root = lineage_root.is_some_and(|root| root.as_str() == member.0.as_str())
                && state.operator_instruction_target_kind.get(key)
                    == Some(&mob_dsl::InstructionTargetKind::MemberAndForks);
            if !(names_member || names_root)
                || state.operator_instruction_effect.get(key)
                    != Some(&mob_dsl::InstructionEffect::Active)
            {
                continue;
            }
            if let (Some(digest), Some((recorded_digest, RecordBody::Journaled(cursor)))) = (
                state.operator_instruction_digest.get(key),
                self.by_slot.get(key),
            ) && digest == recorded_digest
            {
                reads.push((key.clone(), digest.clone(), *cursor));
            }
        }
        reads
    }

    /// The bodies one member's snapshot reads: the held bodies of the shared
    /// records, and `read`, the member-targeted bodies of its snapshot as
    /// their journal rows hold them (slot key, digest, body: its own, and
    /// for a fork its root's records for forks, as
    /// [`Self::member_journal_reads`] names them). What a snapshot built
    /// off the mob's actor is handed, so it carries no other member's body.
    pub(crate) fn for_member(&self, read: Vec<(String, String, Arc<str>)>) -> Self {
        let mut by_slot: BTreeMap<String, (String, RecordBody)> = self
            .by_slot
            .iter()
            .filter(|(_, (_, body))| matches!(body, RecordBody::Held(_)))
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect();
        for (key, digest, body) in read {
            by_slot.insert(key, (digest, RecordBody::Held(body)));
        }
        Self { by_slot }
    }

    /// How many bytes of bodies this store holds in memory.
    #[cfg(test)]
    pub(crate) fn held_body_bytes(&self) -> usize {
        self.by_slot
            .values()
            .map(|(_, body)| match body {
                RecordBody::Held(body) => body.len(),
                RecordBody::Journaled(_) => 0,
            })
            .sum()
    }
}

/// The body `event` journals for the record of `key` at `digest`, when it is
/// that record's committed row.
fn journaled_body<'a>(event: &'a MobEvent, key: &str, digest: &str) -> Option<&'a str> {
    match &event.kind {
        MobEventKind::OperatorInstructionCommitted(committed)
            if committed.slot.machine_key() == key
                && committed
                    .content_sha256
                    .as_ref()
                    .is_some_and(|recorded| recorded.as_str() == digest) =>
        {
            committed.body()
        }
        _ => None,
    }
}

/// How many journal rows [`read_journaled_bodies`] has read, per slot key: a
/// row's probe that a step read none. A row counts the reads of a slot key
/// only it writes, so rows that share a process do not disturb each other.
#[cfg(test)]
static JOURNALED_BODY_ROW_READS: std::sync::Mutex<BTreeMap<String, usize>> =
    std::sync::Mutex::new(BTreeMap::new());

/// The journal rows read so far for the record of slot `key`.
#[cfg(test)]
pub(crate) fn journaled_body_row_reads(key: &str) -> usize {
    JOURNALED_BODY_ROW_READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(key)
        .copied()
        .unwrap_or(0)
}

/// Read from the mob's journal the member-targeted bodies a snapshot needs
/// ([`OperatorInstructionBodies::member_journal_reads`]): one row per
/// record, by its cursor. A row that is not the record's committed row at
/// its digest fails the read, typed, so a snapshot never carries another
/// body.
pub(crate) async fn read_journaled_bodies(
    events: &dyn crate::store::MobEventStore,
    reads: Vec<(String, String, u64)>,
) -> Result<Vec<(String, String, Arc<str>)>, MobError> {
    let mut read = Vec::with_capacity(reads.len());
    for (key, digest, cursor) in reads {
        #[cfg(test)]
        {
            *JOURNALED_BODY_ROW_READS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(key.clone())
                .or_default() += 1;
        }
        let rows = events
            .poll(cursor.saturating_sub(1), 1)
            .await
            .map_err(MobError::from)?;
        let body = rows
            .first()
            .filter(|event| event.cursor == cursor)
            .and_then(|event| journaled_body(event, &key, &digest))
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "the body of operator instruction {key} (digest {digest}) is not in the \
                     mob's journal at row {cursor}"
                ))
            })?;
        read.push((key, digest, Arc::from(body)));
    }
    Ok(read)
}

/// The actor's operator-instruction shell: the bodies, and the delivery
/// bookkeeping it shares with the delivery owner and the status read.
#[derive(Debug, Clone)]
pub(crate) struct OperatorInstructionShell {
    pub(crate) bodies: OperatorInstructionBodies,
    pub(crate) delivery: Arc<OperatorInstructionDeliveryShared>,
}

/// Shell bookkeeping of the delivery owner: the last retryable failure of
/// each member's delivery (shown by the status read, never a lifecycle fact)
/// and the per-member locks a delivery holds while it writes the member's
/// session. Each lock guards the member's release epoch: a release takes the
/// lock and moves the epoch on, and a delivery prepared before that writes
/// nothing, so no delivery lands after a release.
#[derive(Debug)]
pub(crate) struct OperatorInstructionDeliveryShared {
    /// The mob this bookkeeping is of: a host serves several mobs, and a
    /// member's name alone does not say which one a warning is about.
    mob_id: MobId,
    last_failures: std::sync::Mutex<BTreeMap<AgentIdentity, (RetryFailure, FailureStanding)>>,
    member_locks: std::sync::Mutex<BTreeMap<AgentIdentity, Arc<tokio::sync::Mutex<u64>>>>,
    pub(crate) dormant_concurrency: usize,
}

/// A retryable failure of a member's record: its typed class (the closed
/// refusal code, the session error's stable code, or this module's own
/// class) and the text the status read shows as the member's last failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetryFailure {
    pub(crate) class: String,
    pub(crate) text: String,
    /// The member's session that answered that it is not there to take the
    /// record. For a member that is not loaded and still bound to it, only
    /// the member's wake changes that answer ([`wait_for_wake`]).
    absent_session: Option<SessionId>,
    /// Preserve the machine facts captured before the failed work started.
    scope: Option<RetryScope>,
}

impl RetryFailure {
    pub(super) fn new(class: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            class: class.into(),
            text: text.into(),
            absent_session: None,
            scope: None,
        }
    }
}

/// How the mob stands to a member's kept failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureStanding {
    /// The mob tries the record again on its back-off.
    Retried,
    /// The record waits for the member's wake, which tries it again: nothing
    /// is tried while the member is not loaded.
    WaitsForWake,
}

/// What the one log line for a member's kept failure names: the mob, the
/// member, the failure's typed class and how the mob stands to it. Never the
/// failure's text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MemberFailureWarning {
    mob_id: MobId,
    agent_identity: AgentIdentity,
    class: String,
    standing: FailureStanding,
}

impl OperatorInstructionDeliveryShared {
    pub(crate) fn new(mob_id: MobId, dormant_concurrency: usize) -> Arc<Self> {
        Arc::new(Self {
            mob_id,
            last_failures: std::sync::Mutex::new(BTreeMap::new()),
            member_locks: std::sync::Mutex::new(BTreeMap::new()),
            dormant_concurrency: dormant_concurrency.max(1),
        })
    }

    /// The lock a member's delivery and its release share.
    pub(crate) fn member_lock(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Arc<tokio::sync::Mutex<u64>> {
        let mut locks = self
            .member_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(locks.entry(agent_identity.clone()).or_default())
    }

    /// Keep `failure` as the member's last failure, for the status read, and
    /// log it by this module's one rule: a warning at a member's first
    /// failure and again when the failure's class changes, never one per
    /// retry (a failure that never clears is retried for the life of the
    /// mob). The warning names the mob, the member and the class, never the
    /// failure's text. Answers the warning it logged, if it logged one.
    fn record_failure(
        &self,
        agent_identity: &AgentIdentity,
        failure: RetryFailure,
    ) -> Option<MemberFailureWarning> {
        self.keep_failure(agent_identity, failure, FailureStanding::Retried)
    }

    /// Keep `failure` as the last failure of a member whose record waits
    /// for its wake: the member is not loaded and its session is not there
    /// to take the record. For a conversation that stays archived until the
    /// wake that is no fault, and only the wake changes it. A session whose
    /// stored row is gone answers the same way, and nothing here tells the
    /// two apart: for that one the line says less than is wrong, until the
    /// member is woken. Logged once, at INFO, by the rule of
    /// [`Self::record_failure`]. Answers the line it logged, if it logged
    /// one.
    fn record_wait_for_wake(
        &self,
        agent_identity: &AgentIdentity,
        failure: RetryFailure,
    ) -> Option<MemberFailureWarning> {
        self.keep_failure(agent_identity, failure, FailureStanding::WaitsForWake)
    }

    fn keep_failure(
        &self,
        agent_identity: &AgentIdentity,
        failure: RetryFailure,
        standing: FailureStanding,
    ) -> Option<MemberFailureWarning> {
        let class = failure.class.clone();
        let previous = self
            .last_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(agent_identity.clone(), (failure, standing));
        if previous.is_some_and(|(previous, previous_standing)| {
            previous.class == class && previous_standing == standing
        }) {
            return None;
        }
        let warning = MemberFailureWarning {
            mob_id: self.mob_id.clone(),
            agent_identity: agent_identity.clone(),
            class,
            standing,
        };
        match standing {
            FailureStanding::Retried => tracing::warn!(
                mob_id = %warning.mob_id,
                agent_identity = %warning.agent_identity,
                failure = %warning.class,
                "a member's operator instruction record failed; the member stays owed and the \
                 mob goes on trying (logged again only when the failure's class changes)"
            ),
            FailureStanding::WaitsForWake => tracing::info!(
                mob_id = %warning.mob_id,
                agent_identity = %warning.agent_identity,
                reason = %warning.class,
                "a member's operator instruction record waits for the member's wake: its \
                 session takes no record while the member is not loaded, and the record is \
                 tried again when the member wakes"
            ),
        }
        Some(warning)
    }

    /// Forget the member's last failure: its session answered the record.
    /// A record that landed (`recorded`) after failing, or after waiting for
    /// the member's wake, is logged once, so the log shows the end; the next
    /// failure is logged again.
    fn clear_failure(&self, agent_identity: &AgentIdentity, recorded: bool) {
        let failed = self
            .last_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(agent_identity);
        match (failed, recorded) {
            (Some((failed, FailureStanding::Retried)), true) => tracing::info!(
                mob_id = %self.mob_id,
                agent_identity = %agent_identity,
                failure = %failed.class,
                "a member's operator instruction record landed after failing"
            ),
            (Some((waited, FailureStanding::WaitsForWake)), true) => tracing::info!(
                mob_id = %self.mob_id,
                agent_identity = %agent_identity,
                reason = %waited.class,
                "a member's operator instruction record that waited for the member's wake landed"
            ),
            _ => {}
        }
    }

    pub(super) fn last_failure(
        &self,
        agent_identity: &AgentIdentity,
        state: &mob_dsl::MobMachineState,
    ) -> Option<String> {
        self.last_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(agent_identity)
            .filter(|(failure, _)| {
                failure
                    .scope
                    .as_ref()
                    .is_none_or(|scope| scope.current(state, agent_identity))
            })
            .map(|(failure, standing)| match standing {
                FailureStanding::Retried => failure.text.clone(),
                FailureStanding::WaitsForWake => format!(
                    "the record waits for the member's wake, which tries it again: the \
                     member's session takes no record while the member is not loaded ({})",
                    failure.text
                ),
            })
    }

    /// Drop the bookkeeping of members `state` no longer seats. It reads the
    /// roster only for the members it holds bookkeeping for, never the whole
    /// roster.
    fn retain_members(&self, state: &mob_dsl::MobMachineState) {
        let seated = |identity: &AgentIdentity| {
            state
                .identity_to_runtime
                .contains_key(&mob_dsl::AgentIdentity::from_domain(identity))
        };
        self.last_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|identity, _| seated(identity));
        self.member_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|identity, lock| seated(identity) || Arc::strong_count(lock) > 1);
    }
}

impl OperatorInstructionShell {
    pub(crate) fn new(
        bodies: OperatorInstructionBodies,
        delivery: Arc<OperatorInstructionDeliveryShared>,
    ) -> Self {
        Self { bodies, delivery }
    }
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

/// The fork lineage root MobMachine holds for `agent_identity`
/// (`member_instruction_lineage`): the first member of the fork family a
/// fork-derived member belongs to, `None` for a member that is not
/// fork-derived. The one read every snapshot, body read and status row of a
/// seated member takes its root from; the shell keeps no copy.
pub(crate) fn member_lineage_root(
    state: &mob_dsl::MobMachineState,
    agent_identity: &AgentIdentity,
) -> Option<AgentIdentity> {
    state
        .member_instruction_lineage
        .get(&mob_dsl::AgentIdentity::from_domain(agent_identity))
        .map(|root| AgentIdentity::from(root.0.as_str()))
}

/// The root a fork of `source` seated as `child` records: the root `source`
/// itself holds in MobMachine when it is fork-derived, else `source`. A
/// child whose root would be its own name has no lineage (the records for
/// that name select it already).
pub(crate) fn fork_lineage_root(
    state: &mob_dsl::MobMachineState,
    source: &AgentIdentity,
    child: &AgentIdentity,
) -> Option<AgentIdentity> {
    let root = member_lineage_root(state, source).unwrap_or_else(|| source.clone());
    (&root != child).then_some(root)
}

/// Whether the record of `key` in `state` selects `agent_identity`, a member
/// of profile `member_profile` whose fork lineage root is `lineage_root`.
fn record_selects(
    state: &mob_dsl::MobMachineState,
    key: &str,
    agent_identity: &AgentIdentity,
    member_profile: &str,
    lineage_root: Option<&AgentIdentity>,
) -> bool {
    let Some(kind) = state.operator_instruction_target_kind.get(key) else {
        return false;
    };
    let profile = state
        .operator_instruction_target_profile
        .get(key)
        .map_or("", String::as_str);
    let member = state
        .operator_instruction_target_member
        .get(key)
        .map(|member| member.0.as_str());
    mob_dsl::operator_instruction_target_applies_to_lineage(
        *kind,
        profile,
        member,
        Some(member_profile),
        agent_identity.as_str(),
        lineage_root.map(AgentIdentity::as_str),
    )
}

/// The record target of `key` in `state`, in the public vocabulary.
fn record_target(
    state: &mob_dsl::MobMachineState,
    key: &str,
) -> Result<OperatorInstructionTarget, MobError> {
    let kind = state
        .operator_instruction_target_kind
        .get(key)
        .copied()
        .ok_or_else(|| {
            MobError::Internal(format!(
                "MobMachine holds the operator instruction record {key} without a target"
            ))
        })?;
    OperatorInstructionTarget::from_machine_parts(
        kind,
        state
            .operator_instruction_target_profile
            .get(key)
            .map_or("", String::as_str),
        state
            .operator_instruction_target_member
            .get(key)
            .map(|member| member.0.as_str()),
    )
}

fn machine_slot(key: &str) -> Result<InstructionSlot, MobError> {
    InstructionSlot::from_machine_key(key).map_err(|error| {
        MobError::Internal(format!(
            "MobMachine holds an operator instruction slot key that is not a slot: {error}"
        ))
    })
}

fn machine_revision(key: &str, revision: u64) -> Result<InstructionRevision, MobError> {
    InstructionRevision::new(revision).map_err(|_| {
        MobError::Internal(format!(
            "MobMachine holds the operator instruction record {key} at revision 0"
        ))
    })
}

/// Whether the record of `key` in `state` is member-targeted and not in the
/// snapshot of `agent_identity`, a member whose fork lineage root is
/// `lineage_root`: a record for a member alone that names another member,
/// or a record for a member and its forks that names neither the member
/// nor its root. Such a record is in the snapshots of the members it names
/// or reaches only.
fn record_targets_another_member(
    state: &mob_dsl::MobMachineState,
    key: &str,
    agent_identity: &AgentIdentity,
    lineage_root: Option<&AgentIdentity>,
) -> bool {
    let Some(member) = state.operator_instruction_target_member.get(key) else {
        return false;
    };
    let names_member = member.0.as_str() == agent_identity.as_str();
    match state.operator_instruction_target_kind.get(key) {
        Some(mob_dsl::InstructionTargetKind::Member) => !names_member,
        Some(mob_dsl::InstructionTargetKind::MemberAndForks) => {
            !names_member && lineage_root.is_none_or(|root| root.as_str() != member.0.as_str())
        }
        _ => false,
    }
}

/// One member's whole snapshot at the machine's generation: the shared
/// records (every member's, or a profile's), the member-targeted records
/// that name this member and, for a fork-derived member, the records
/// written for its fork lineage root and its forks, each with its body when
/// it is Active and its target selects the member (Absent otherwise, so a
/// member that left a profile's selector revokes the slot). Another
/// member's member-targeted record is not in it: a record that moves to
/// another member leaves this member's snapshot, and its session revokes a
/// slot its target no longer names. So a snapshot's size follows the shared
/// records, the member's own and its root's records for forks, never the
/// number of other members that hold a record.
///
/// `lineage_root` is the member's fork lineage root: MobMachine's own
/// ([`member_lineage_root`]) for a seated member, and for a fork child that
/// is not seated yet the root its seat records ([`fork_lineage_root`]).
///
/// `bodies` holds the shared records' bodies. The member-targeted bodies
/// come from it too when the caller resolved them
/// ([`OperatorInstructionBodies::for_member`]), or from `journal`, the mob's
/// events in cursor order, at a start that has them in hand.
pub(crate) fn member_instruction_record(
    state: &mob_dsl::MobMachineState,
    bodies: &OperatorInstructionBodies,
    journal: Option<&[MobEvent]>,
    mob_id: &MobId,
    agent_identity: &AgentIdentity,
    member_profile: &str,
    lineage_root: Option<&AgentIdentity>,
) -> Result<InstructionTargetRecord, MobError> {
    let mut slots = Vec::new();
    for (key, revision) in &state.operator_instruction_revision {
        if record_targets_another_member(state, key, agent_identity, lineage_root) {
            continue;
        }
        let slot = machine_slot(key)?;
        let revision = machine_revision(key, *revision)?;
        let selected = state.operator_instruction_effect.get(key)
            == Some(&mob_dsl::InstructionEffect::Active)
            && record_selects(state, key, agent_identity, member_profile, lineage_root);
        let body = if selected {
            let digest = state
                .operator_instruction_digest
                .get(key)
                .map(String::as_str)
                .unwrap_or_default();
            let body = bodies.body(key, digest, journal).ok_or_else(|| {
                MobError::Internal(format!(
                    "the body of operator instruction {slot} (digest {digest}) is not in the \
                     mob's journal"
                ))
            })?;
            Some(body.to_owned())
        } else {
            None
        };
        slots.push(InstructionTargetRecordSlot {
            slot,
            revision,
            body,
        });
    }
    Ok(InstructionTargetRecord {
        mob_id: mob_id.to_string(),
        agent_identity: agent_identity.to_string(),
        generation: state.operator_instruction_generation,
        slots,
    })
}

/// The profile MobMachine holds for a seated member.
pub(crate) fn member_profile(
    state: &mob_dsl::MobMachineState,
    agent_identity: &AgentIdentity,
) -> String {
    state
        .member_profile_names
        .get(&mob_dsl::AgentIdentity::from_domain(agent_identity))
        .cloned()
        .unwrap_or_default()
}

/// How many current members the record of `key` selects. A member-targeted
/// record selects its one member when it is seated, and one written for a
/// member and its forks also the seated members whose fork lineage root
/// that member is: both are looked up (the member in the seats, the forks
/// in MobMachine's lineage), not searched for among the seats.
pub(crate) fn matched_members(state: &mob_dsl::MobMachineState, key: &str) -> u64 {
    let kind = state.operator_instruction_target_kind.get(key);
    if matches!(
        kind,
        Some(
            mob_dsl::InstructionTargetKind::Member | mob_dsl::InstructionTargetKind::MemberAndForks
        )
    ) {
        let Some(member) = state.operator_instruction_target_member.get(key) else {
            return 0;
        };
        let named = u64::from(state.identity_to_runtime.contains_key(member));
        if kind != Some(&mob_dsl::InstructionTargetKind::MemberAndForks) {
            return named;
        }
        let forks = state
            .member_instruction_lineage
            .iter()
            .filter(|(fork, root)| {
                *root == member && *fork != member && state.identity_to_runtime.contains_key(*fork)
            })
            .count() as u64;
        return named + forks;
    }
    state
        .identity_to_runtime
        .keys()
        .filter(|identity| {
            let profile = state
                .member_profile_names
                .get(*identity)
                .map_or("", String::as_str);
            // A shared record: its target reads no lineage.
            record_selects(
                state,
                key,
                &AgentIdentity::from(identity.0.as_str()),
                profile,
                None,
            )
        })
        .count() as u64
}

/// The widest member snapshot a mob's records allow once a write is applied,
/// and what it is made of, in records or in Active body bytes: MobMachine's
/// bound (`mob_machine_instruction_widest_of`), with the names it reads.
///
/// Any name may be seated as a fork of another, so the bound takes, over
/// the names the member-targeted records name, the most one name holds of
/// its own together with the most another name's records pass to its
/// forks, and adds the shared records. A write MobMachine refuses for the
/// slot limit or the Active byte budget is refused because this snapshot
/// would be full; the refusal is the typed one, and the mob's log names
/// the member and the make-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WidestSnapshot {
    /// The member whose snapshot would be the widest.
    pub(crate) member: String,
    /// What the shared records (every member's, or a profile's) count.
    pub(crate) shared: u64,
    /// What the member-targeted records that name the member count.
    pub(crate) own: u64,
    /// The other member whose records for its forks count the most, when
    /// any does: the member's snapshot would hold them were it seated as a
    /// fork of that member.
    pub(crate) forks_of: Option<String>,
    /// What that other member's records for its forks count.
    pub(crate) from_forks: u64,
}

impl WidestSnapshot {
    /// The whole snapshot: what the limit is held against.
    pub(crate) fn total(&self) -> u64 {
        self.shared
            .saturating_add(self.own)
            .saturating_add(self.from_forks)
    }

    /// The widest of `tallies` (per name: what it holds of its own, and how
    /// much of that its forks take) over `shared`; `None` when no
    /// member-targeted record names anyone (every snapshot is the shared
    /// records).
    fn of(shared: u64, tallies: &BTreeMap<&str, (u64, u64)>) -> Option<Self> {
        let mut top: Option<(&str, u64)> = None;
        let mut second: Option<(&str, u64)> = None;
        for (name, (_, fork)) in tallies {
            match top {
                Some((_, most)) if *fork <= most => {
                    if second.is_none_or(|(_, next)| *fork > next) {
                        second = Some((*name, *fork));
                    }
                }
                Some(previous) => {
                    second = Some(previous);
                    top = Some((*name, *fork));
                }
                None => top = Some((*name, *fork)),
            }
        }
        let mut widest: Option<Self> = None;
        for (name, (own, _)) in tallies {
            let from_another = match top {
                Some((top_name, _)) if top_name != *name => top,
                Some(_) => second,
                None => None,
            };
            let (forks_of, from_forks) = match from_another {
                Some((other, count)) if count > 0 => (Some(other.to_owned()), count),
                _ => (None, 0),
            };
            let candidate = Self {
                member: (*name).to_owned(),
                shared,
                own: *own,
                forks_of,
                from_forks,
            };
            if widest
                .as_ref()
                .is_none_or(|widest| candidate.total() > widest.total())
            {
                widest = Some(candidate);
            }
        }
        widest
    }
}

/// The widest member snapshot, in records, once `slot` is written with
/// `kind` and `member` over the records `state` holds (MobMachine's
/// `mob_machine_instruction_write_snapshot_slots`, with its names).
pub(crate) fn widest_snapshot_slots_after_write(
    state: &mob_dsl::MobMachineState,
    slot: &str,
    kind: mob_dsl::InstructionTargetKind,
    member: Option<&str>,
) -> Option<WidestSnapshot> {
    let mut shared = 0_u64;
    let mut tallies = BTreeMap::<&str, (u64, u64)>::new();
    let written = std::iter::once((member, kind));
    let others = state
        .operator_instruction_target_kind
        .iter()
        .filter(|(other, _)| other.as_str() != slot)
        .map(|(other, other_kind)| {
            (
                state
                    .operator_instruction_target_member
                    .get(other)
                    .map(|name| name.0.as_str()),
                *other_kind,
            )
        });
    for (record_member, record_kind) in written.chain(others) {
        tally_record(
            &mut shared,
            &mut tallies,
            record_member,
            Some(record_kind),
            1,
        );
    }
    WidestSnapshot::of(shared, &tallies)
}

/// The widest member snapshot, in Active body bytes, once `slot` is written
/// Active at `body_bytes` with `kind` and `member` over the records `state`
/// holds (MobMachine's `mob_machine_instruction_write_snapshot_active_bytes`,
/// with its names).
pub(crate) fn widest_snapshot_active_bytes_after_write(
    state: &mob_dsl::MobMachineState,
    slot: &str,
    body_bytes: u64,
    kind: mob_dsl::InstructionTargetKind,
    member: Option<&str>,
) -> Option<WidestSnapshot> {
    let mut shared = 0_u64;
    let mut tallies = BTreeMap::<&str, (u64, u64)>::new();
    let written = std::iter::once((member, Some(kind), body_bytes));
    let others = state
        .operator_instruction_effect
        .iter()
        .filter(|(other, effect)| {
            other.as_str() != slot && **effect == mob_dsl::InstructionEffect::Active
        })
        .map(|(other, _)| {
            (
                state
                    .operator_instruction_target_member
                    .get(other)
                    .map(|name| name.0.as_str()),
                state.operator_instruction_target_kind.get(other).copied(),
                state
                    .operator_instruction_body_bytes
                    .get(other)
                    .copied()
                    .unwrap_or(0),
            )
        });
    for (record_member, record_kind, record_bytes) in written.chain(others) {
        tally_record(
            &mut shared,
            &mut tallies,
            record_member,
            record_kind,
            record_bytes,
        );
    }
    WidestSnapshot::of(shared, &tallies)
}

/// Count one record into the tallies of a widest snapshot: a member-targeted
/// record (kind Member or MemberAndForks, naming a member) under its
/// member's own, and one for a member and its forks also under what the
/// member's forks take; any other record as shared.
fn tally_record<'a>(
    shared: &mut u64,
    tallies: &mut BTreeMap<&'a str, (u64, u64)>,
    member: Option<&'a str>,
    kind: Option<mob_dsl::InstructionTargetKind>,
    count: u64,
) {
    match (member, kind) {
        (Some(name), Some(mob_dsl::InstructionTargetKind::Member)) => {
            let tally = tallies.entry(name).or_insert((0, 0));
            tally.0 = tally.0.saturating_add(count);
        }
        (Some(name), Some(mob_dsl::InstructionTargetKind::MemberAndForks)) => {
            let tally = tallies.entry(name).or_insert((0, 0));
            tally.0 = tally.0.saturating_add(count);
            tally.1 = tally.1.saturating_add(count);
        }
        _ => *shared = shared.saturating_add(count),
    }
}

/// Whether a member's build carries its snapshot at birth: the mob has
/// recorded a generation and the build mints its session. A build that
/// continues an existing session carries nothing (that member receives its
/// snapshot by delivery).
pub(crate) fn birth_carries_member_instructions(
    request: &meerkat_core::service::CreateSessionRequest,
    state: &mob_dsl::MobMachineState,
) -> bool {
    state.operator_instruction_generation != 0
        && request.build.as_ref().is_some_and(|build| {
            build.session_build_intent() == meerkat_core::SessionBuildIntent::Mint
                && build.resume_session.is_some()
        })
}

/// Carry a member's snapshot in the session its build mints: the new session
/// is born with its target, so its first run applies it, and the member's
/// owed delivery then answers "already recorded" without a write. A build
/// that continues an existing session carries nothing (that member receives
/// its snapshot by delivery), nor does a mob that never recorded a
/// generation. `bodies`, `journal` and `lineage_root` are as
/// [`member_instruction_record`] reads them: the member is not seated yet,
/// so a fork's birth names the root its seat records.
#[allow(clippy::too_many_arguments)]
pub(crate) fn carry_member_instruction_birth(
    request: &mut meerkat_core::service::CreateSessionRequest,
    state: &mob_dsl::MobMachineState,
    bodies: &OperatorInstructionBodies,
    journal: Option<&[MobEvent]>,
    mob_id: &MobId,
    agent_identity: &AgentIdentity,
    member_profile: &str,
    lineage_root: Option<&AgentIdentity>,
) -> Result<(), MobError> {
    if !birth_carries_member_instructions(request, state) {
        return Ok(());
    }
    let Some(carrier) = request
        .build
        .as_mut()
        .and_then(|build| build.resume_session.as_mut())
    else {
        return Ok(());
    };
    let record = member_instruction_record(
        state,
        bodies,
        journal,
        mob_id,
        agent_identity,
        member_profile,
        lineage_root,
    )?;
    carrier
        .record_instruction_target(record)
        .map(|_| ())
        .map_err(|error| {
            MobError::Internal(format!(
                "the new session of member {agent_identity} cannot carry its operator \
                 instruction snapshot: {error}"
            ))
        })
}

// ---------------------------------------------------------------------------
// Delivery
// ---------------------------------------------------------------------------

/// MobMachine's answer for the birth of a durable fork child, read in one
/// actor step before the child is seated.
#[derive(Debug)]
pub(crate) struct ForkMemberInstructionBirth {
    /// The fork lineage root the child's seat records ([`fork_lineage_root`]
    /// over the fork's source), `None` when the child has no lineage. The
    /// fork carries it to the seat, so the seat records the root this
    /// snapshot was built with.
    pub(crate) root: Option<AgentIdentity>,
    /// The child's whole snapshot at the mob's generation for its committed
    /// session, when the mob has recorded a generation: the fork records it
    /// there before the seat.
    pub(crate) delivery: Option<MemberInstructionDelivery>,
}

/// The route sealed with the snapshot. Only the actor issues a nonce.
/// Keep this separate from the public delivery capability and wire format.
#[derive(Debug)]
pub(crate) struct MemberInstructionAttempt {
    pub(crate) nonce: String,
    pub(crate) owed_generation: u64,
    pub(crate) mob_id: mob_dsl::MobId,
    pub(crate) agent_runtime_id: mob_dsl::AgentRuntimeId,
    pub(crate) member_generation: mob_dsl::Generation,
    pub(crate) fence_token: mob_dsl::FenceToken,
    pub(crate) host_id: Option<mob_dsl::HostId>,
    pub(crate) binding_generation: Option<u64>,
}

pub(crate) type MemberInstructionFeedback = (
    Box<MemberInstructionAttempt>,
    MemberInstructionDeliveryOutcome,
);

/// MobMachine's answer to one delivery request.
#[derive(Debug)]
pub(crate) enum MemberInstructionPreparation {
    /// Record this snapshot in the member's session.
    Deliver(MemberInstructionDelivery, Box<MemberInstructionAttempt>),
    /// Record this snapshot in a placed member's session, on its member
    /// host over the supervisor bridge.
    DeliverPlaced {
        attempt: Box<MemberInstructionAttempt>,
        delivery: MemberInstructionDelivery,
        route: PlacedMemberInstructionRoute,
    },
    /// Nothing to deliver now: the member is not owed, its seat or binding
    /// has no session yet, it is retiring, its spawn has not activated yet,
    /// it is blocked, or the mob is not running.
    NotNow,
}

/// What a member session did with a delivered snapshot.
#[derive(Debug, Clone)]
pub(crate) enum MemberInstructionDeliveryOutcome {
    /// The session holds the snapshot at `generation` (written now, or
    /// already recorded).
    Recorded {
        agent_identity: AgentIdentity,
        session_id: SessionId,
        generation: u64,
    },
    /// The session refused it for a reason no retry changes.
    Blocked {
        agent_identity: AgentIdentity,
        session_id: SessionId,
        generation: u64,
        block: mob_dsl::MemberInstructionBlock,
    },
}

/// How the delivery owner reads a session's answer.
pub(crate) enum DeliveryResult {
    Settled(MemberInstructionDeliveryOutcome),
    Retry(RetryFailure),
}

/// How long one wait of a member's wake for its operator instruction record
/// may take off the mob's actor: the wait for a delivery in flight for the
/// member, and the session's answer to the write. Past it the wake goes on
/// and the member stays owed. A write still under way ends on its own.
pub(crate) const WAKE_INSTRUCTION_RECORD_BOUND: Duration = Duration::from_secs(5);

/// What a member's wake did with the snapshot the member is owed.
pub(crate) enum WakeInstructionRecord {
    /// Nothing was written: the member's release moved on since the snapshot
    /// was prepared.
    NotWritten,
    /// The session answered: the snapshot is recorded, or the session
    /// refused it for a cause that blocks the member.
    Settled(MemberInstructionDeliveryOutcome),
    /// The session already holds a later generation under this mob's id.
    SessionAhead { session_generation: u64 },
    /// The write failed or did not answer within the bound: the member stays
    /// owed. The actor checks the wake and the preparation before reporting it.
    Failed(Box<RetryFailure>),
}

/// The typed class of a refusal: its closed code as hosts read it.
fn refusal_class(code: InstructionSetErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{code:?}"))
}

/// The typed class of a failed record: the closed refusal code, or the
/// session error's stable code. Never an error's text.
fn record_failure_class(error: &SessionInstructionError) -> String {
    match error {
        SessionInstructionError::Refused(refusal) => refusal_class(refusal.code()),
        SessionInstructionError::DurabilityUnavailable => {
            refusal_class(InstructionSetErrorCode::DurabilityUnavailable)
        }
        SessionInstructionError::Session(error) => error.code().to_string(),
    }
}

/// A member's delivery lock and the release epoch read under it. A wake
/// carries it from its epoch step to its write, so the write faces the very
/// lock the epoch was read under: a lock the bookkeeping pruned and made
/// anew in between (a retirement that released and completed) would start
/// at the same number again.
#[derive(Debug)]
pub(crate) struct MemberRelease {
    lock: Arc<tokio::sync::Mutex<u64>>,
    epoch: u64,
}

/// `agent_identity`'s release epoch, read under the member's delivery lock,
/// off the mob's actor: a delivery in flight for the member holds the lock
/// while it writes the member's session, and is waited for here, at most
/// `bound`. `None` past the bound.
pub(crate) async fn member_release_epoch(
    shared: &OperatorInstructionDeliveryShared,
    agent_identity: &AgentIdentity,
    bound: Duration,
) -> Option<MemberRelease> {
    let lock = shared.member_lock(agent_identity);
    let epoch = tokio::time::timeout(bound, async { *lock.lock().await })
        .await
        .ok()?;
    Some(MemberRelease { lock, epoch })
}

/// Record one member's prepared snapshot in its local session at the
/// member's wake, off the mob's actor, as the delivery owner records it:
/// under the member's delivery lock, and only while the member's release
/// epoch is still `release`'s, the one read before the snapshot was prepared
/// (a release that landed since moved it on, and nothing is written after
/// it). The lock is the one that epoch was read under.
///
/// The write runs on a task of its own and is waited for at most `bound`:
/// a session that is waiting for its turn boundary or its store does not
/// hold the wake, and the write, still under the member's lock, ends on its
/// own. Return the answer without touching status. The actor first checks
/// the wake fence, then matches the diagnostic to the machine's preparation.
pub(crate) async fn record_owed_snapshot_at_wake(
    session_service: Arc<dyn super::session_service::MobSessionService>,
    agent_identity: AgentIdentity,
    delivery: MemberInstructionDelivery,
    release: MemberRelease,
    bound: Duration,
) -> WakeInstructionRecord {
    let session_id = delivery.session_id().clone();
    let generation = delivery.generation();
    let write = crate::tokio::spawn(async move {
        let held = release.lock.lock().await;
        if *held != release.epoch {
            return None;
        }
        let answer = session_service
            .record_member_instruction_target(delivery)
            .await;
        drop(held);
        Some(answer)
    });
    let answer = match tokio::time::timeout(bound, write).await {
        Ok(Ok(Some(answer))) => answer,
        Ok(Ok(None)) => return WakeInstructionRecord::NotWritten,
        Ok(Err(_)) => {
            return WakeInstructionRecord::Failed(Box::new(RetryFailure::new(
                "record_task_ended",
                "the record's task ended without an answer",
            )));
        }
        Err(_) => {
            return WakeInstructionRecord::Failed(Box::new(RetryFailure::new(
                "timed_out",
                format!(
                    "the member's session did not answer the record within {} s",
                    bound.as_secs()
                ),
            )));
        }
    };
    match answer {
        Ok(receipt) if receipt.target_generation > generation => {
            WakeInstructionRecord::SessionAhead {
                session_generation: receipt.target_generation,
            }
        }
        answer => {
            match classify_delivery_result(&agent_identity, &session_id, generation, answer) {
                DeliveryResult::Settled(outcome) => WakeInstructionRecord::Settled(outcome),
                DeliveryResult::Retry(failure) => WakeInstructionRecord::Failed(Box::new(failure)),
            }
        }
    }
}

/// A record receipt states what the session actually holds. A delayed or
/// inconsistent answer cannot stand for the generation this attempt sent.
fn recorded_generation(
    generation: u64,
    receipt: meerkat_core::InstructionRecordReceipt,
) -> Result<u64, RetryFailure> {
    let observed = receipt.target_generation;
    let class = match observed.cmp(&generation) {
        std::cmp::Ordering::Equal => return Ok(observed),
        std::cmp::Ordering::Less => "session_generation_below_delivery",
        std::cmp::Ordering::Greater => "session_generation_above_mob",
    };
    Err(RetryFailure::new(
        class,
        format!(
            "the member session reported operator instruction generation {observed} \
             for delivery generation {generation}"
        ),
    ))
}

fn classify_delivery_result(
    agent_identity: &AgentIdentity,
    session_id: &SessionId,
    generation: u64,
    result: Result<meerkat_core::InstructionRecordReceipt, SessionInstructionError>,
) -> DeliveryResult {
    let blocked = |block| {
        DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Blocked {
            agent_identity: agent_identity.clone(),
            session_id: session_id.clone(),
            generation,
            block,
        })
    };
    let retry = |error: &SessionInstructionError| {
        DeliveryResult::Retry(RetryFailure {
            class: record_failure_class(error),
            text: error.to_string(),
            // The session is not there for the record: it was never loaded
            // in this process, or its owner holds it archived until the
            // member's wake.
            scope: None,
            absent_session: matches!(
                error,
                SessionInstructionError::Session(
                    meerkat_core::service::SessionError::NotFound { .. }
                )
            )
            .then(|| session_id.clone()),
        })
    };
    match result {
        Ok(receipt) => match recorded_generation(generation, receipt) {
            Ok(recorded) => DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Recorded {
                agent_identity: agent_identity.clone(),
                session_id: session_id.clone(),
                generation: recorded,
            }),
            Err(failure) => DeliveryResult::Retry(failure),
        },
        // Only a service that keeps no durable session document answers
        // this (the in-memory service, and the default of a wrapper that
        // does not forward the record): a permanent condition, so the
        // member is blocked. A durable service whose store fails answers a
        // store error, which is retried below.
        Err(SessionInstructionError::DurabilityUnavailable) => {
            blocked(mob_dsl::MemberInstructionBlock::DurabilityUnavailable)
        }
        Err(SessionInstructionError::Refused(InstructionWriteError::OwnedBySession)) => {
            blocked(mob_dsl::MemberInstructionBlock::OwnedBySession)
        }
        Err(SessionInstructionError::Refused(InstructionWriteError::OwnedByOtherMob)) => {
            blocked(mob_dsl::MemberInstructionBlock::OwnedByOtherMob)
        }
        Err(SessionInstructionError::Refused(InstructionWriteError::SlotManagedByActivation {
            ..
        })) => blocked(mob_dsl::MemberInstructionBlock::SlotManagedByActivation),
        // Every other failure leaves the member owed and is tried again.
        Err(other) => retry(&other),
    }
}

/// How the delivery owner reads a placed member's host's answer: as a local
/// session's for a record or a typed refusal; a member host that does not
/// serve the command blocks the member `member_host_unsupported`; another
/// incarnation on the host, or a round trip that did not land, is retried.
fn classify_placed_delivery_result(
    agent_identity: &AgentIdentity,
    session_id: &SessionId,
    generation: u64,
    result: Result<meerkat_core::InstructionRecordReceipt, PlacedInstructionFailure>,
) -> DeliveryResult {
    let blocked = |block| {
        DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Blocked {
            agent_identity: agent_identity.clone(),
            session_id: session_id.clone(),
            generation,
            block,
        })
    };
    match result {
        Ok(receipt) => {
            classify_delivery_result(agent_identity, session_id, generation, Ok(receipt))
        }
        Err(PlacedInstructionFailure::HostUnsupported) => {
            blocked(mob_dsl::MemberInstructionBlock::MemberHostUnsupported)
        }
        // A record that cannot fit the comms frame can never reach the
        // member host: the member is blocked until a write changes its
        // snapshot, not retried.
        Err(PlacedInstructionFailure::Oversized { bytes }) => {
            tracing::warn!(
                member = %agent_identity,
                bytes,
                "a placed member's operator-instruction record is past the bridge frame budget; \
                 the member is blocked member_host_unsupported until a write changes its snapshot"
            );
            blocked(mob_dsl::MemberInstructionBlock::MemberHostUnsupported)
        }
        Err(PlacedInstructionFailure::Refused(code)) => match code {
            // A governed member host takes no operator-instruction record
            // without prepared authorization, which nothing mints for one
            // yet: final, not retried.
            InstructionSetErrorCode::PreparedAuthorizationRequired => {
                blocked(mob_dsl::MemberInstructionBlock::MemberHostUnsupported)
            }
            InstructionSetErrorCode::DurabilityUnavailable => {
                blocked(mob_dsl::MemberInstructionBlock::DurabilityUnavailable)
            }
            InstructionSetErrorCode::OwnedBySession => {
                blocked(mob_dsl::MemberInstructionBlock::OwnedBySession)
            }
            InstructionSetErrorCode::OwnedByOtherMob => {
                blocked(mob_dsl::MemberInstructionBlock::OwnedByOtherMob)
            }
            InstructionSetErrorCode::SlotManagedByActivation => {
                blocked(mob_dsl::MemberInstructionBlock::SlotManagedByActivation)
            }
            other => DeliveryResult::Retry(RetryFailure::new(
                refusal_class(other),
                format!("the member's session on its member host refused the record: {other:?}"),
            )),
        },
        Err(PlacedInstructionFailure::Stale) => DeliveryResult::Retry(RetryFailure::new(
            "member_host_stale",
            "the member host holds another incarnation of the member",
        )),
        Err(PlacedInstructionFailure::Failed(error)) => DeliveryResult::Retry(RetryFailure::new(
            "member_host_unreached",
            format!("the record did not reach the member's host: {error}"),
        )),
    }
}

/// One owed member's delivery, as the delivery owner schedules it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeliveryLane {
    Live,
    Dormant,
    Placed,
}

/// Scheduling can defer exactly the obligation that went to the session.
/// MobMachine replaces the nonce on preparation and drops it on a seat or
/// carrier change, including a replacement that reuses the same session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RetryScope {
    Prepared { nonce: String, owed_generation: u64 },
    Preparing(Box<PreparationScope>),
}

/// There is no new attempt to match yet. Associate a lock wait or body
/// read with the exact obligation and seat the actor observed, including
/// any existing preparation. Never mint a nonce for diagnostic purposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PreparationScope {
    owed_generation: u64,
    runtime: mob_dsl::AgentRuntimeId,
    generation: mob_dsl::Generation,
    fence: mob_dsl::FenceToken,
    session: mob_dsl::SessionId,
    binding: Option<u64>,
    prior_attempt: Option<String>,
}

impl PreparationScope {
    fn capture(state: &mob_dsl::MobMachineState, id: &mob_dsl::AgentIdentity) -> Option<Self> {
        let material = state.member_runtime_material_for_identity(id)?;
        Some(Self {
            owed_generation: *state.member_instruction_owed.get(id)?,
            runtime: state.identity_to_runtime.get(id)?.clone(),
            generation: material.generation,
            fence: material.fence_token,
            session: state.member_session_bindings.get(id)?.clone(),
            binding: state
                .current_placed_spawn_host_binding_generations
                .get(id)
                .copied(),
            prior_attempt: state.member_instruction_attempts.get(id).cloned(),
        })
    }
}

impl From<&MemberInstructionAttempt> for RetryScope {
    fn from(attempt: &MemberInstructionAttempt) -> Self {
        Self::Prepared {
            nonce: attempt.nonce.clone(),
            owed_generation: attempt.owed_generation,
        }
    }
}

impl RetryScope {
    pub(super) fn before_preparation(
        state: &mob_dsl::MobMachineState,
        identity: &AgentIdentity,
    ) -> Option<Self> {
        let id = mob_dsl::AgentIdentity::from_domain(identity);
        PreparationScope::capture(state, &id).map(|scope| Self::Preparing(Box::new(scope)))
    }

    /// A wake that still owns its wake turn can already have lost this
    /// instruction attempt. Only the machine's current preparation can
    /// update diagnostics. Credit and refusal still go through MobMachine.
    pub(super) fn report_failure(
        &self,
        shared: &OperatorInstructionDeliveryShared,
        state: &mob_dsl::MobMachineState,
        identity: &AgentIdentity,
        mut failure: RetryFailure,
    ) {
        if self.current(state, identity) {
            failure.scope = Some(self.clone());
            shared.record_failure(identity, failure);
        }
    }

    pub(super) fn clear_failure(
        &self,
        shared: &OperatorInstructionDeliveryShared,
        state: &mob_dsl::MobMachineState,
        identity: &AgentIdentity,
        recorded: bool,
    ) {
        if self.current(state, identity) {
            shared.clear_failure(identity, recorded);
        }
    }

    fn current(&self, state: &mob_dsl::MobMachineState, identity: &AgentIdentity) -> bool {
        let id = mob_dsl::AgentIdentity::from_domain(identity);
        match self {
            Self::Prepared {
                nonce,
                owed_generation,
            } => {
                state.member_instruction_attempts.get(&id) == Some(nonce)
                    && state.member_instruction_owed.get(&id) == Some(owed_generation)
            }
            Self::Preparing(scope) => {
                PreparationScope::capture(state, &id).as_ref() == Some(scope.as_ref())
            }
        }
    }
}

#[derive(Debug)]
struct RetryState {
    owed_generation: u64,
    /// A failure or deferral belongs to its original preparation.
    /// A new attempt drops the expired timer's scope.
    scope: Option<RetryScope>,
    delay: Duration,
    next_attempt: Instant,
    /// A scan saw the member not Live since this retry was armed. When the
    /// member is Live again its retry starts over, so every wake of an owed
    /// member is an attempt, by whichever path the member was materialized.
    seen_not_live: bool,
    /// Set while the member's record waits for the member's wake
    /// ([`wait_for_wake`]): the session the member was bound to when that
    /// session answered that it is not there. No attempt is due while it is
    /// set; the retry starts over when the member is Live, when the member
    /// is bound to another session, or when it is owed another generation.
    waits_on_session: Option<mob_dsl::SessionId>,
}

/// Whether `identity` is materialized Live in `state`.
fn member_is_live(state: &mob_dsl::MobMachineState, identity: &AgentIdentity) -> bool {
    matches!(
        state
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(identity)),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    )
}

/// The session `identity` is bound to in `state`.
fn bound_session<'a>(
    state: &'a mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Option<&'a mob_dsl::SessionId> {
    state
        .member_session_bindings
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
}

/// Follow one member's materialization in its retry: answer whether the
/// retry still stands. A retry stands for the obligation it was armed for
/// (`owed_generation`: a later generation, or a member no longer owed, starts
/// over) until the member wakes: one that a scan saw not Live and that is
/// Live now starts over, and is tried at once. A retry that waits for the
/// member's wake also starts over when the member is bound to another
/// session than the one that answered (`bound_session`).
fn retry_stands(
    state: &mut RetryState,
    owed_generation: Option<u64>,
    live: bool,
    bound_session: Option<&mob_dsl::SessionId>,
) -> bool {
    if owed_generation != Some(state.owed_generation) {
        return false;
    }
    if state
        .waits_on_session
        .as_ref()
        .is_some_and(|session| bound_session != Some(session))
    {
        return false;
    }
    if !live {
        state.seen_not_live = true;
        return true;
    }
    !state.seen_not_live
}

/// The members a scan may deliver to now, from one published machine state:
/// owed, in a running or stopped mob, with a born and bound session, not
/// retiring and with its spawn settled, local or placed alike (a placed
/// member's delivery goes to its member host). MobMachine decides each
/// delivery when it is prepared; this only schedules.
fn deliverable_members(
    state: &mob_dsl::MobMachineState,
) -> Vec<(AgentIdentity, u64, DeliveryLane)> {
    if !matches!(
        state.lifecycle_phase,
        mob_dsl::MobPhase::Running | mob_dsl::MobPhase::Stopped
    ) {
        return Vec::new();
    }
    state
        .member_instruction_owed
        .iter()
        .filter(|(identity, _)| {
            !state.member_seat_session_unborn.contains(*identity)
                && state.member_session_bindings.contains_key(*identity)
                && state
                    .identity_to_runtime
                    .get(*identity)
                    .and_then(|runtime| state.member_state_markers.get(runtime))
                    != Some(&mob_dsl::MobMemberState::Retiring)
                && !state.spawn_exec_phase.contains_key(*identity)
        })
        .map(|(identity, generation)| {
            let lane = if state.member_placement.contains_key(identity) {
                DeliveryLane::Placed
            } else {
                match state.member_materialization.get(identity) {
                    Some(
                        mob_dsl::MemberMaterializationPhase::Live
                        | mob_dsl::MemberMaterializationPhase::Waking,
                    ) => DeliveryLane::Live,
                    _ => DeliveryLane::Dormant,
                }
            };
            (AgentIdentity::from(identity.0.as_str()), *generation, lane)
        })
        .collect()
}

/// The delivery owner of one mob: an actor-lifetime task that delivers every
/// owed member's snapshot. Its wake is the machine-state watch (a write, a
/// seat, a born session and every feedback publish it), with a slow safety
/// scan and per-member retry backoff for retryable failures. A member that
/// is not loaded and whose session is not there to take the record has no
/// back-off: its record waits for the member's wake ([`wait_for_wake`]).
pub(crate) struct OperatorInstructionDeliveryReconciler {
    handle: MobHandle,
    shared: Arc<OperatorInstructionDeliveryShared>,
}

/// Bind every retry to the machine observation that produced it, including
/// a deferral before a delivery attempt exists.
enum DeliveryAnswer {
    NotPrepared {
        scope: Option<RetryScope>,
        failure: Option<RetryFailure>,
    },
    Released,
    Prepared(Box<MemberInstructionAttempt>, DeliveryResult),
}

type DeliveryAttempt = (AgentIdentity, DeliveryAnswer);

/// A delivery attempt's end with the work guard the delivery has held since
/// it entered its lane (see `work_guard`): the guard goes on into the
/// feedback of a settled outcome and ends when that feedback has landed.
type GuardedDeliveryAttempt = (DeliveryAttempt, super::work_guard::WorkGuard);

#[cfg(not(target_arch = "wasm32"))]
type DeliveryFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = GuardedDeliveryAttempt> + Send>>;
#[cfg(target_arch = "wasm32")]
type DeliveryFuture = std::pin::Pin<Box<dyn std::future::Future<Output = GuardedDeliveryAttempt>>>;

/// One delivery wave's feedback to the actor: the members it carries and
/// whether it reached MobMachine.
type FeedbackResult = (Vec<(AgentIdentity, RetryScope)>, Result<(), MobError>);

#[cfg(not(target_arch = "wasm32"))]
type FeedbackFuture = std::pin::Pin<Box<dyn std::future::Future<Output = FeedbackResult> + Send>>;
#[cfg(target_arch = "wasm32")]
type FeedbackFuture = std::pin::Pin<Box<dyn std::future::Future<Output = FeedbackResult>>>;

/// What woke the delivery owner.
enum DeliveryWake {
    Closed,
    MachineChanged,
    Settled(GuardedDeliveryAttempt),
    Fed(FeedbackResult),
    ScanDue,
}

/// The delivery owner's loop state.
#[derive(Default)]
struct DeliveryLanes {
    live: FuturesUnordered<DeliveryFuture>,
    dormant: FuturesUnordered<DeliveryFuture>,
    placed: FuturesUnordered<DeliveryFuture>,
    feedback: FuturesUnordered<FeedbackFuture>,
    /// Members with a delivery in a lane.
    in_flight: BTreeSet<AgentIdentity>,
    /// Members whose outcome is on its way to MobMachine: not delivered
    /// again until it lands.
    feeding: BTreeSet<AgentIdentity>,
    retry: BTreeMap<AgentIdentity, RetryState>,
}

impl OperatorInstructionDeliveryReconciler {
    pub(crate) async fn run_owned(
        handle: MobHandle,
        shared: Arc<OperatorInstructionDeliveryShared>,
    ) {
        Self { handle, shared }.run().await;
    }

    async fn run(self) {
        let actor_closed = self.handle.command_tx.clone();
        let mut machine_changes = Some(self.handle.machine_state_changes());
        let mut lanes = DeliveryLanes::default();
        let mut deadline = super::ReconcileScanDeadline::first_scan(Instant::now(), SCAN_DEBOUNCE);
        loop {
            let wake = tokio::select! {
                () = actor_closed.closed() => DeliveryWake::Closed,
                () = super::wait_for_machine_state_change(&mut machine_changes) => {
                    DeliveryWake::MachineChanged
                }
                Some(settled) = lanes.live.next(), if !lanes.live.is_empty() => {
                    DeliveryWake::Settled(settled)
                }
                Some(settled) = lanes.dormant.next(), if !lanes.dormant.is_empty() => {
                    DeliveryWake::Settled(settled)
                }
                Some(settled) = lanes.placed.next(), if !lanes.placed.is_empty() => {
                    DeliveryWake::Settled(settled)
                }
                Some(fed) = lanes.feedback.next(), if !lanes.feedback.is_empty() => {
                    DeliveryWake::Fed(fed)
                }
                () = tokio::time::sleep(deadline.sleep_duration(Instant::now())) => {
                    DeliveryWake::ScanDue
                }
            };
            match wake {
                DeliveryWake::Closed => break,
                DeliveryWake::MachineChanged => {
                    deadline.pull_earlier(Instant::now(), SCAN_DEBOUNCE);
                }
                DeliveryWake::Settled(settled) => {
                    self.settle(settled, &mut lanes);
                    deadline.pull_earlier(Instant::now(), SCAN_DEBOUNCE);
                }
                DeliveryWake::Fed((members, result)) => {
                    for (member, _) in &members {
                        lanes.feeding.remove(member);
                    }
                    if let Err(error) = result {
                        // The obligations stay owed: back off, then deliver
                        // again (a session that recorded answers without a
                        // write).
                        tracing::debug!(
                            error = %error,
                            "operator instruction delivery feedback did not reach the mob"
                        );
                        let state = self.handle.machine_state_watch_rx.borrow();
                        let owed = Self::owed_generations(&state);
                        for (member, scope) in members {
                            if scope.current(&state, &member) {
                                back_off(&mut lanes.retry, &owed, &member, Some(scope));
                            }
                        }
                    }
                    deadline.pull_earlier(Instant::now(), SCAN_DEBOUNCE);
                }
                DeliveryWake::ScanDue => {
                    let next = self.scan(&mut lanes);
                    deadline.rearm(Instant::now(), next);
                }
            }
        }
    }

    /// The generation each owed member is owed, from the published state.
    fn owed_generations(state: &mob_dsl::MobMachineState) -> BTreeMap<AgentIdentity, u64> {
        state
            .member_instruction_owed
            .iter()
            .map(|(identity, generation)| (AgentIdentity::from(identity.0.as_str()), *generation))
            .collect()
    }

    /// Start every deliverable member's delivery the lanes have room for,
    /// and answer when the next scan is due.
    fn scan(&self, lanes: &mut DeliveryLanes) -> Duration {
        let candidates = {
            let state = self.handle.machine_state_watch_rx.borrow();
            self.shared.retain_members(&state);
            // A mob with nothing owed and nothing under way has nothing to
            // scan: the next machine change or the safety interval wakes it.
            if state.member_instruction_owed.is_empty()
                && lanes.in_flight.is_empty()
                && lanes.feeding.is_empty()
                && lanes.retry.is_empty()
            {
                return super::RECONCILE_SAFETY_INTERVAL;
            }
            let candidates = deliverable_members(&state);
            let owed = candidates
                .iter()
                .map(|(identity, generation, _)| (identity, *generation))
                .collect::<BTreeMap<_, _>>();
            // A retry is for one obligation, until the member wakes.
            lanes.retry.retain(|identity, retry| {
                if retry
                    .scope
                    .as_ref()
                    .is_some_and(|scope| !scope.current(&state, identity))
                {
                    // A replacement may already have reported its own failure.
                    // The status read filters the old scope independently.
                    return false;
                }
                retry_stands(
                    retry,
                    owed.get(identity).copied(),
                    member_is_live(&state, identity),
                    bound_session(&state, identity),
                )
            });
            candidates
        };
        let now = Instant::now();
        for (identity, generation, lane) in candidates {
            if lanes.in_flight.contains(&identity) || lanes.feeding.contains(&identity) {
                continue;
            }
            // A record that waits for its member's wake is not due on any
            // clock: its retry stands until a fact ends it (above).
            if lanes.retry.get(&identity).is_some_and(|state| {
                state.owed_generation == generation
                    && (state.waits_on_session.is_some() || now < state.next_attempt)
            }) {
                continue;
            }
            let (pool, bound) = match lane {
                DeliveryLane::Live => (&mut lanes.live, LIVE_DELIVERY_CONCURRENCY),
                DeliveryLane::Dormant => (&mut lanes.dormant, self.shared.dormant_concurrency),
                DeliveryLane::Placed => (&mut lanes.placed, PLACED_DELIVERY_CONCURRENCY),
            };
            if pool.len() >= bound {
                continue;
            }
            // A new attempt acquires its own nonce. Keep the delay for
            // exponential back-off, but the old timer has now fired.
            if let Some(retry) = lanes.retry.get_mut(&identity) {
                retry.scope = None;
            }
            lanes.in_flight.insert(identity.clone());
            // A delivery in flight holds a work guard, taken here where it
            // enters its lane and carried to the end of its feedback.
            let work_guard = self.handle.work_guards.take("member_instruction_delivery");
            let delivery =
                Self::deliver_one(self.handle.clone(), Arc::clone(&self.shared), identity);
            pool.push(Box::pin(async move { (delivery.await, work_guard) }));
        }
        next_scan_in(&lanes.retry, now)
    }

    /// The machine prepares a snapshot before delivery to the session.
    async fn deliver_one(
        handle: MobHandle,
        shared: Arc<OperatorInstructionDeliveryShared>,
        agent_identity: AgentIdentity,
    ) -> DeliveryAttempt {
        let preparing = RetryScope::before_preparation(
            &handle.machine_state_watch_rx.borrow(),
            &agent_identity,
        );
        let lock = shared.member_lock(&agent_identity);
        let epoch = *lock.lock().await;
        let (delivery, route, attempt) = match handle
            .prepare_member_instruction_delivery(&agent_identity)
            .await
        {
            Ok(MemberInstructionPreparation::Deliver(delivery, attempt)) => {
                (delivery, None, attempt)
            }
            Ok(MemberInstructionPreparation::DeliverPlaced {
                delivery,
                route,
                attempt,
            }) => (delivery, Some(route), attempt),
            Ok(MemberInstructionPreparation::NotNow) => {
                return (
                    agent_identity,
                    DeliveryAnswer::NotPrepared {
                        scope: preparing,
                        failure: None,
                    },
                );
            }
            Err(error) => {
                return (
                    agent_identity,
                    DeliveryAnswer::NotPrepared {
                        scope: preparing,
                        failure: Some(RetryFailure::new(
                            "snapshot_not_prepared",
                            error.to_string(),
                        )),
                    },
                );
            }
        };
        let session_id = delivery.session_id().clone();
        let generation = delivery.generation();
        // The member's release waits for this write; the lock is let go
        // before the feedback goes to the actor. A release that landed since
        // this delivery began moved the epoch on: nothing is written after
        // it.
        let held = lock.lock().await;
        if *held != epoch {
            return (agent_identity, DeliveryAnswer::Released);
        }
        let result = match route {
            None => classify_delivery_result(
                &agent_identity,
                &session_id,
                generation,
                Arc::clone(&handle.session_service)
                    .record_member_instruction_target(delivery)
                    .await,
            ),
            Some(route) => classify_placed_delivery_result(
                &agent_identity,
                &session_id,
                generation,
                record_placed_member_instruction_target(
                    &handle.supervisor_bridge,
                    &route,
                    &delivery,
                )
                .await,
            ),
        };
        drop(held);
        (agent_identity, DeliveryAnswer::Prepared(attempt, result))
    }

    /// Collect one settled delivery and every other one already settled,
    /// and feed their outcomes to MobMachine in one batch (one journal row
    /// for the recorded ones). The feedback runs beside the lanes, so a
    /// delivery in flight keeps moving while the actor answers it.
    fn settle(&self, first: GuardedDeliveryAttempt, lanes: &mut DeliveryLanes) {
        let mut settled = vec![first];
        while let Some(Some(next)) = lanes.live.next().now_or_never() {
            settled.push(next);
        }
        while let Some(Some(next)) = lanes.dormant.next().now_or_never() {
            settled.push(next);
        }
        while let Some(Some(next)) = lanes.placed.next().now_or_never() {
            settled.push(next);
        }
        // Use one published state for membership, obligation and sleep.
        let state = self.handle.machine_state_watch_rx.borrow();
        let owed = Self::owed_generations(&state);
        let mut outcomes = Vec::new();
        let mut members = Vec::new();
        // The guards of the deliveries whose outcome goes to MobMachine:
        // they end when the feedback below has landed.
        let mut feeding_guards = Vec::new();
        for ((identity, result), work_guard) in settled {
            lanes.in_flight.remove(&identity);
            let (attempt, result) = match result {
                DeliveryAnswer::Released => {
                    lanes.retry.remove(&identity);
                    work_guard.settle();
                    continue;
                }
                DeliveryAnswer::NotPrepared { scope, failure } => {
                    // Even a deferral without an error can race replacement.
                    // Never impose the old obligation's timer on its successor.
                    if let Some(scope) = scope
                        && scope.current(&state, &identity)
                    {
                        if let Some(mut failure) = failure {
                            failure.scope = Some(scope.clone());
                            self.shared.record_failure(&identity, failure);
                        }
                        back_off(&mut lanes.retry, &owed, &identity, Some(scope));
                    } else {
                        lanes.retry.remove(&identity);
                    }
                    work_guard.settle();
                    continue;
                }
                DeliveryAnswer::Prepared(attempt, result) => (attempt, result),
            };
            match result {
                DeliveryResult::Settled(outcome) => {
                    feeding_guards.push(work_guard);
                    lanes.retry.remove(&identity);
                    let scope = RetryScope::from(attempt.as_ref());
                    scope.clear_failure(
                        &self.shared,
                        &state,
                        &identity,
                        matches!(outcome, MemberInstructionDeliveryOutcome::Recorded { .. }),
                    );
                    lanes.feeding.insert(identity.clone());
                    members.push((identity, scope));
                    // Only MobMachine can admit a record or refusal.
                    outcomes.push((attempt, outcome));
                }
                DeliveryResult::Retry(mut failure) => {
                    let scope = RetryScope::Prepared {
                        nonce: attempt.nonce,
                        owed_generation: attempt.owed_generation,
                    };
                    if !scope.current(&state, &identity) {
                        lanes.retry.remove(&identity);
                        work_guard.settle();
                        continue;
                    }
                    tracing::debug!(
                        agent_identity = %identity,
                        failure = %failure.text,
                        "operator instruction delivery failed"
                    );
                    // A member that is not loaded and whose session, the one
                    // it is still bound to, is not there to take the record:
                    // only the member's wake changes that answer, and the
                    // record is tried again at the wake. It waits for the
                    // wake; no clock asks the member's session again.
                    let waits_on = failure
                        .absent_session
                        .as_ref()
                        .map(mob_dsl::SessionId::from_domain)
                        .filter(|session| {
                            !member_is_live(&state, &identity)
                                && bound_session(&state, &identity) == Some(session)
                        });
                    failure.scope = Some(scope.clone());
                    match waits_on {
                        Some(session) => {
                            self.shared.record_wait_for_wake(&identity, failure);
                            wait_for_wake(&mut lanes.retry, &owed, &identity, session, scope);
                        }
                        None => {
                            self.shared.record_failure(&identity, failure);
                            back_off(&mut lanes.retry, &owed, &identity, Some(scope));
                        }
                    }
                    work_guard.settle();
                }
            }
        }
        if outcomes.is_empty() {
            return;
        }
        let handle = self.handle.clone();
        lanes.feedback.push(Box::pin(async move {
            let result = handle.settle_member_instruction_deliveries(outcomes).await;
            for work_guard in feeding_guards {
                work_guard.settle();
            }
            (members, result)
        }));
    }
}

/// How long until the next scan is due, from the retries that stand: the
/// soonest attempt that is on a clock, never sooner than the debounce and
/// never later than the safety interval. A record that waits for its
/// member's wake is on no clock and sets no scan: what ends its wait is a
/// change of the machine's state, which wakes the owner by itself. Counting
/// it here would have the owner scan at the debounce's pace for as long as
/// the record waits.
fn next_scan_in(retry: &BTreeMap<AgentIdentity, RetryState>, now: Instant) -> Duration {
    retry
        .values()
        .filter(|state| state.waits_on_session.is_none())
        .map(|state| state.next_attempt.saturating_duration_since(now))
        .min()
        .unwrap_or(super::RECONCILE_SAFETY_INTERVAL)
        .max(SCAN_DEBOUNCE)
        .min(super::RECONCILE_SAFETY_INTERVAL)
}

/// A member still owed waits before its next attempt, longer each time, so
/// an obligation that cannot land now never spins; one no longer owed is
/// forgotten.
fn back_off(
    retry: &mut BTreeMap<AgentIdentity, RetryState>,
    owed: &BTreeMap<AgentIdentity, u64>,
    identity: &AgentIdentity,
    scope: Option<RetryScope>,
) {
    let Some(owed_generation) = owed.get(identity).copied() else {
        retry.remove(identity);
        return;
    };
    let now = Instant::now();
    let state = retry.entry(identity.clone()).or_insert(RetryState {
        owed_generation,
        scope: None,
        delay: FIRST_RETRY_DELAY,
        next_attempt: now,
        seen_not_live: false,
        waits_on_session: None,
    });
    if state.owed_generation != owed_generation {
        state.owed_generation = owed_generation;
        state.delay = FIRST_RETRY_DELAY;
    }
    // An attempt that is backed off is on a clock again.
    state.scope = scope;
    state.waits_on_session = None;
    state.next_attempt = now + state.delay;
    state.delay = (state.delay * 2).min(MAX_RETRY_DELAY);
}

/// A member still owed whose record waits for its wake: the member is not
/// Live and `session`, the one it is bound to, answered that it is not there
/// to take the record. Only the member's wake changes that answer, and the
/// record is tried again at the wake: by the wake's own step where a
/// delivery causes the wake, within that step's bounds, and by this owner
/// at once when the member is Live. So nothing is due on a clock: the retry
/// stands until the member is Live, is bound to another session or is owed
/// another generation ([`retry_stands`]), and is tried at once then. The
/// wait changes nothing in what a wake orders before a run (the mobs guide,
/// "Operator instructions", has those limits). A member no longer owed is
/// forgotten.
fn wait_for_wake(
    retry: &mut BTreeMap<AgentIdentity, RetryState>,
    owed: &BTreeMap<AgentIdentity, u64>,
    identity: &AgentIdentity,
    session: mob_dsl::SessionId,
    scope: RetryScope,
) {
    let Some(owed_generation) = owed.get(identity).copied() else {
        retry.remove(identity);
        return;
    };
    retry.insert(
        identity.clone(),
        RetryState {
            owed_generation,
            scope: Some(scope),
            delay: FIRST_RETRY_DELAY,
            next_attempt: Instant::now(),
            // The member is not Live now: its wake starts the retry over.
            seen_not_live: true,
            waits_on_session: Some(session),
        },
    );
}

// ---------------------------------------------------------------------------
// Handle surface
// ---------------------------------------------------------------------------

impl MobHandle {
    /// Write one operator instruction: the slot's body at a revision, for
    /// the members the target selects (every member, a profile's members, or
    /// one member). The receipt returns once the committed record is durable
    /// in the mob's journal; every member whose snapshot it changes is owed
    /// it, and the mob records it in their sessions asynchronously (a
    /// dormant member's session store-only, without waking it). Each
    /// member's session applies it at its next fresh run start. Host verb
    /// (`AdminHost`); never an agent tool.
    ///
    /// # Errors
    ///
    /// [`OperatorInstructionError::Refused`] for a typed refusal (a body
    /// digest that is not the body's, a stale or conflicting revision, the
    /// per-slot body limit, the slot limit and the active budget of a
    /// member's snapshot),
    /// [`OperatorInstructionError::MobTerminal`] for a completed or destroyed
    /// mob, and [`OperatorInstructionError::Mob`] when the mob cannot answer.
    pub async fn set_operator_instruction(
        &self,
        write: OperatorInstructionWrite,
    ) -> Result<OperatorInstructionReceipt, OperatorInstructionError> {
        write.target.validate()?;
        let computed = InstructionContentDigest::for_body(&write.body);
        if let Some(declared) = &write.content_sha256
            && *declared != computed
        {
            return Err(OperatorInstructionError::Refused(
                InstructionWriteError::DigestMismatch {
                    declared: declared.clone(),
                    computed,
                },
            ));
        }
        self.send_actor_command(|reply_tx| MobCommand::SetOperatorInstruction {
            write: Box::new(write),
            digest: computed,
            reply_tx,
        })
        .await?
    }

    /// Revoke one operator instruction at a higher revision: the record
    /// keeps its target, and its members are owed the revoke. Host verb
    /// (`AdminHost`).
    ///
    /// # Errors
    ///
    /// As [`Self::set_operator_instruction`]; an unknown slot is refused
    /// typed.
    pub async fn revoke_operator_instruction(
        &self,
        slot: InstructionSlot,
        revision: InstructionRevision,
    ) -> Result<OperatorInstructionReceipt, OperatorInstructionError> {
        self.send_actor_command(|reply_tx| MobCommand::RevokeOperatorInstruction {
            slot,
            revision,
            reply_tx,
        })
        .await?
    }

    /// How many members are owed an operator-instruction snapshot their
    /// sessions have not recorded, from the mob machine's published state:
    /// no session is read. A non-authoritative composition (a host's
    /// candidate launch) delivers none of them, so a host can say how many
    /// it leaves to the authoritative launch.
    #[must_use]
    pub fn operator_instruction_owed_members(&self) -> usize {
        self.machine_state_watch_rx
            .borrow()
            .member_instruction_owed
            .len()
    }

    /// The mob's operator-instruction status: its records and, for one page
    /// of members, each member's residency, delivery state, and per slot the
    /// member's desired view, its session's recorded target and the committed
    /// entry that put it in effect. Reads the committed session documents
    /// and never wakes or materializes a member; a member whose session
    /// cannot be read is reported with its reason, and the page still
    /// answers. Read verb (`ReadHistory`).
    ///
    /// # Errors
    ///
    /// [`OperatorInstructionError::Refused`] for a limit outside 1 to 200,
    /// [`OperatorInstructionError::Mob`] when the mob cannot answer.
    pub async fn operator_instruction_status(
        &self,
        query: OperatorInstructionStatusQuery,
    ) -> Result<OperatorInstructionStatusPage, OperatorInstructionError> {
        let limit = query
            .limit
            .unwrap_or(OPERATOR_INSTRUCTION_STATUS_DEFAULT_LIMIT);
        if limit == 0 || limit > OPERATOR_INSTRUCTION_STATUS_MAX_LIMIT {
            return Err(OperatorInstructionError::Refused(
                InstructionWriteError::InvalidRequest(format!(
                    "a status page holds 1 to {OPERATOR_INSTRUCTION_STATUS_MAX_LIMIT} members"
                )),
            ));
        }
        self.admit_control_scope(mob_dsl::ControlScope::ReadHistory)
            .await?;
        let state = self.machine_state_watch_rx.borrow().clone();
        let desired = desired_records(&state, &query)?;
        let mut members = state
            .identity_to_runtime
            .keys()
            .map(|identity| AgentIdentity::from(identity.0.as_str()))
            .filter(|identity| {
                query
                    .agent_identity
                    .as_ref()
                    .is_none_or(|wanted| wanted == identity)
            })
            .filter(|identity| {
                query
                    .profile
                    .as_ref()
                    .is_none_or(|profile| member_profile(&state, identity) == profile.as_str())
            })
            .collect::<Vec<_>>();
        members.sort();
        let total = members.len();
        let page = members
            .into_iter()
            .skip(query.offset)
            .take(limit)
            .collect::<Vec<_>>();
        let next_offset = (query.offset.saturating_add(page.len()) < total)
            .then(|| query.offset.saturating_add(page.len()));
        let mut reads = self.read_page_member_instructions(&state, &page).await;
        let mut statuses = Vec::with_capacity(page.len());
        for identity in page {
            let read = reads.remove(&identity);
            statuses.push(
                self.member_instruction_status(&state, &desired, &identity, read)
                    .await,
            );
        }
        Ok(OperatorInstructionStatusPage {
            mob_id: self.mob_id().clone(),
            generation: state.operator_instruction_generation,
            desired,
            members: statuses,
            next_offset,
        })
    }

    /// Read the operator-instruction state of a page's member sessions in
    /// one call, so the session service resolves each model's lowering once
    /// for the page. An unborn seat, a member without a session binding and
    /// a placed member (its session is on its member host) are not read.
    async fn read_page_member_instructions(
        &self,
        state: &mob_dsl::MobMachineState,
        page: &[AgentIdentity],
    ) -> BTreeMap<AgentIdentity, Result<SessionInstructionRead, SessionInstructionError>> {
        let mut members = Vec::new();
        let mut session_ids = Vec::new();
        for identity in page {
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
            if state.member_seat_session_unborn.contains(&dsl_identity)
                || state.member_placement.contains_key(&dsl_identity)
            {
                continue;
            }
            if let Some(session_id) = state
                .member_session_bindings
                .get(&dsl_identity)
                .and_then(|session| SessionId::parse(&session.0).ok())
            {
                members.push(identity.clone());
                session_ids.push(session_id);
            }
        }
        if session_ids.is_empty() {
            return BTreeMap::new();
        }
        let mut reads = self
            .session_service
            .read_member_instructions(&session_ids)
            .await
            .into_iter();
        members
            .into_iter()
            .map(|identity| {
                let read = reads.next().unwrap_or_else(|| {
                    Err(SessionInstructionError::Session(
                        meerkat_core::service::SessionError::Agent(
                            meerkat_core::error::AgentError::InternalError(
                                "the session service answered fewer operator instruction reads \
                                 than the page asked for"
                                    .to_string(),
                            ),
                        ),
                    ))
                });
                (identity, read)
            })
            .collect()
    }

    async fn member_instruction_status(
        &self,
        state: &mob_dsl::MobMachineState,
        desired: &[OperatorInstructionRecordStatus],
        identity: &AgentIdentity,
        fetched: Option<Result<SessionInstructionRead, SessionInstructionError>>,
    ) -> MemberInstructionStatus {
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let profile = member_profile(state, identity);
        let unborn = state.member_seat_session_unborn.contains(&dsl_identity);
        let residency = if unborn {
            MemberInstructionResidency::Unborn
        } else {
            match state.member_materialization.get(&dsl_identity) {
                Some(
                    mob_dsl::MemberMaterializationPhase::Live
                    | mob_dsl::MemberMaterializationPhase::Waking,
                ) => MemberInstructionResidency::Live,
                _ => MemberInstructionResidency::Dormant,
            }
        };
        let recorded_generation = state
            .member_instruction_recorded
            .get(&dsl_identity)
            .copied();
        let delivery_state =
            if let Some(block) = state.member_instruction_blocked.get(&dsl_identity) {
                MemberInstructionDeliveryState::Blocked {
                    reason: block_reason(*block),
                }
            } else if let Some(generation) = state.member_instruction_owed.get(&dsl_identity) {
                MemberInstructionDeliveryState::Owed {
                    generation: *generation,
                    last_failure: self
                        .operator_instruction_delivery
                        .last_failure(identity, state),
                }
            } else {
                MemberInstructionDeliveryState::Current
            };
        let session_id = state
            .member_session_bindings
            .get(&dsl_identity)
            .and_then(|session| SessionId::parse(&session.0).ok());
        let member_host = state.member_placement.get(&dsl_identity);
        let (read, effective_read) = match (fetched, unborn, member_host) {
            // An unborn seat has no session to read: nothing is effective.
            (_, true, _) => (None, MemberInstructionEffectiveRead::Ok),
            // A placed member's session is on its member host, which this
            // read does not reach: its delivery facts are the mob's.
            (_, false, Some(host)) => (
                None,
                MemberInstructionEffectiveRead::Unreadable {
                    reason: format!(
                        "the member's session is on member host {}, which this read does not \
                         reach; the delivery state is the mob's",
                        host.as_str()
                    ),
                },
            ),
            (Some(Ok(read)), false, None) => (Some(read), MemberInstructionEffectiveRead::Ok),
            (Some(Err(error)), false, None) => (
                None,
                MemberInstructionEffectiveRead::Unreadable {
                    reason: error.to_string(),
                },
            ),
            (None, false, None) => (
                None,
                MemberInstructionEffectiveRead::Unreadable {
                    reason: "the member has no session binding".to_string(),
                },
            ),
        };
        let live_channel_open = self.member_live_channel_open(session_id.as_ref()).await;
        // The session's resolved lowering, as its service reads it. Every
        // lowering that carries an entry applies a recorded change at the
        // next fresh run start (a model that lowers System rows only inside
        // the leading prefix is asked with the entry placed there). A read
        // that tells no lowering is answered as a wire that carries no
        // entry (`slot_status_lowering`).
        let lowering = slot_status_lowering(read.as_ref());
        // The records of the member's snapshot: the shared records, its own
        // and, for a fork-derived member, the records written for its fork
        // lineage root and its forks (the root MobMachine holds for it).
        // Any other member-targeted record is listed only while this
        // member's session still records it or has it in effect (a record
        // that moved away, until the session revokes it).
        let lineage_root = member_lineage_root(state, identity);
        let slots = desired
            .iter()
            .filter(|record| match &record.target {
                OperatorInstructionTarget::Member {
                    agent_identity,
                    include_forks,
                } if agent_identity != identity
                    && !(*include_forks && lineage_root.as_ref() == Some(agent_identity)) =>
                {
                    read.as_ref().is_some_and(|read| {
                        read.target
                            .as_ref()
                            .is_some_and(|target| target.slot(&record.slot).is_some())
                            || read.effective.slot(&record.slot).is_some_and(|slot| {
                                slot.effect() == meerkat_core::InstructionEffect::Active
                            })
                    })
                }
                _ => true,
            })
            .map(|record| {
                member_slot_status(
                    record,
                    identity,
                    &profile,
                    lineage_root.as_ref(),
                    read.as_ref(),
                    &delivery_state,
                    unborn,
                    lowering,
                )
            })
            .collect();
        MemberInstructionStatus {
            agent_identity: identity.clone(),
            profile: ProfileName::from(profile.as_str()),
            residency,
            delivery: MemberInstructionDeliveryStatus {
                recorded_generation,
                state: delivery_state,
            },
            slots,
            effective_read,
            live_channel_open,
        }
    }

    #[cfg(feature = "openai-live")]
    async fn member_live_channel_open(&self, session_id: Option<&SessionId>) -> bool {
        match (&self.runtime_adapter, session_id) {
            (Some(runtime), Some(session_id)) => runtime
                .live_active_channel_for_session(session_id)
                .await
                .is_some(),
            _ => false,
        }
    }

    #[cfg(not(feature = "openai-live"))]
    async fn member_live_channel_open(&self, _session_id: Option<&SessionId>) -> bool {
        false
    }

    /// MobMachine prepares one owed member's delivery.
    pub(crate) async fn prepare_member_instruction_delivery(
        &self,
        agent_identity: &AgentIdentity,
    ) -> Result<MemberInstructionPreparation, MobError> {
        self.send_actor_command(|reply_tx| MobCommand::PrepareMemberInstructionDelivery {
            agent_identity: agent_identity.clone(),
            reply_tx,
        })
        .await?
    }

    /// Record a durable fork child's operator instruction snapshot in its
    /// committed session `fork_session_id`, before the child is seated, and
    /// answer the fork lineage root its seat records.
    ///
    /// The actor reads MobMachine's state in one step: the root `child`
    /// descends from as a fork of `source`, and, when the mob has recorded
    /// a generation, the child's whole snapshot under that root (the shared
    /// records, and the records written for the root and its forks). The
    /// committed child has no live actor, so the session service records
    /// the snapshot store-only, before the seat, and
    /// the delivery MobMachine owes the child at its seat answers "already
    /// recorded". A mob that never recorded a generation writes nothing.
    pub(crate) async fn record_fork_member_instruction_birth(
        &self,
        source: &AgentIdentity,
        child: &AgentIdentity,
        profile_name: &ProfileName,
        fork_session_id: &SessionId,
    ) -> Result<Option<AgentIdentity>, MobError> {
        let birth = self
            .send_actor_command(|reply_tx| MobCommand::PrepareForkMemberInstructionBirth {
                source: source.clone(),
                child: child.clone(),
                profile_name: profile_name.clone(),
                fork_session_id: fork_session_id.clone(),
                reply_tx,
            })
            .await??;
        if let Some(delivery) = birth.delivery {
            let generation = delivery.generation();
            let receipt = Arc::clone(&self.session_service)
                .record_member_instruction_target(delivery)
                .await
                .map_err(|error| {
                    MobError::Internal(format!(
                        "the session of fork child {child} did not take its operator \
                         instruction snapshot: {error}"
                    ))
                })?;
            recorded_generation(generation, receipt).map_err(|failure| {
                MobError::Internal(format!(
                    "the session of fork child {child} did not confirm its operator \
                     instruction snapshot: {}",
                    failure.text
                ))
            })?;
        }
        Ok(birth.root)
    }

    /// Feed what member sessions did with delivered snapshots back to
    /// MobMachine.
    pub(crate) async fn settle_member_instruction_deliveries(
        &self,
        outcomes: Vec<MemberInstructionFeedback>,
    ) -> Result<(), MobError> {
        self.send_actor_command(|reply_tx| MobCommand::SettleMemberInstructionDeliveries {
            outcomes,
            reply_tx,
        })
        .await?
    }
}

fn block_reason(block: mob_dsl::MemberInstructionBlock) -> MemberInstructionBlockReason {
    match block {
        mob_dsl::MemberInstructionBlock::MemberHostUnsupported => {
            MemberInstructionBlockReason::MemberHostUnsupported
        }
        mob_dsl::MemberInstructionBlock::SlotManagedByActivation => {
            MemberInstructionBlockReason::SlotManagedByActivation
        }
        mob_dsl::MemberInstructionBlock::DurabilityUnavailable => {
            MemberInstructionBlockReason::DurabilityUnavailable
        }
        mob_dsl::MemberInstructionBlock::OwnedBySession => {
            MemberInstructionBlockReason::OwnedBySession
        }
        mob_dsl::MemberInstructionBlock::OwnedByOtherMob => {
            MemberInstructionBlockReason::OwnedByOtherMob
        }
    }
}

fn core_effect(effect: mob_dsl::InstructionEffect) -> meerkat_core::InstructionEffect {
    match effect {
        mob_dsl::InstructionEffect::Absent => meerkat_core::InstructionEffect::Absent,
        mob_dsl::InstructionEffect::Active => meerkat_core::InstructionEffect::Active,
    }
}

/// The mob's records a status query names, sorted by slot.
fn desired_records(
    state: &mob_dsl::MobMachineState,
    query: &OperatorInstructionStatusQuery,
) -> Result<Vec<OperatorInstructionRecordStatus>, MobError> {
    let mut desired = Vec::new();
    for (key, revision) in &state.operator_instruction_revision {
        let slot = machine_slot(key)?;
        if query
            .namespace
            .as_ref()
            .is_some_and(|namespace| *namespace != slot.namespace)
            || query.key.as_ref().is_some_and(|wanted| *wanted != slot.key)
        {
            continue;
        }
        let effect = core_effect(
            state
                .operator_instruction_effect
                .get(key)
                .copied()
                .unwrap_or_default(),
        );
        let active = effect == meerkat_core::InstructionEffect::Active;
        desired.push(OperatorInstructionRecordStatus {
            revision: machine_revision(key, *revision)?,
            effect,
            target: record_target(state, key)?,
            content_sha256: if active {
                state
                    .operator_instruction_digest
                    .get(key)
                    .and_then(|digest| InstructionContentDigest::new(digest.clone()).ok())
            } else {
                None
            },
            body_bytes: active
                .then(|| state.operator_instruction_body_bytes.get(key).copied())
                .flatten(),
            slot,
        });
    }
    desired.sort_by(|left, right| left.slot.cmp(&right.slot));
    Ok(desired)
}

/// One slot's status for one member, whose fork lineage root is
/// `lineage_root`.
#[allow(clippy::too_many_arguments)]
fn member_slot_status(
    record: &OperatorInstructionRecordStatus,
    identity: &AgentIdentity,
    profile: &str,
    lineage_root: Option<&AgentIdentity>,
    read: Option<&SessionInstructionRead>,
    delivery: &MemberInstructionDeliveryState,
    unborn: bool,
    lowering: meerkat_core::InstructionLowering,
) -> MemberInstructionSlotStatus {
    let selected = record
        .target
        .selects_in_lineage(identity, profile, lineage_root);
    let desired = MemberInstructionSlotView {
        revision: record.revision,
        effect: if record.effect == meerkat_core::InstructionEffect::Active && selected {
            meerkat_core::InstructionEffect::Active
        } else {
            meerkat_core::InstructionEffect::Absent
        },
    };
    let recorded =
        read.and_then(|read| read.target.as_ref())
            .and_then(|target| {
                target.slots().iter().find(|slot| {
                    slot.namespace == record.slot.namespace && slot.key == record.slot.key
                })
            })
            .map(|slot| MemberInstructionSlotView {
                revision: slot.revision,
                effect: slot.effect,
            });
    let effective = read
        .and_then(|read| read.effective.slot(&record.slot))
        .map(|slot| MemberInstructionEffectiveSlot {
            revision: slot.revision(),
            effect: slot.effect(),
            entry_sequence: slot.entry_sequence(),
            kind: slot.entry_kind(),
            run_id: slot.run_id().cloned(),
            message_index: slot.message_index(),
        });
    let in_effect = effective.as_ref().is_some_and(|effective| {
        effective.revision == desired.revision && effective.effect == desired.effect
    });
    let state_of_slot = if desired.effect == meerkat_core::InstructionEffect::Absent
        && recorded.is_none_or(|view| view.effect == meerkat_core::InstructionEffect::Absent)
        && effective
            .as_ref()
            .is_none_or(|effective| effective.effect == meerkat_core::InstructionEffect::Absent)
    {
        MemberInstructionSlotState::NotTargeted
    } else if in_effect {
        MemberInstructionSlotState::Effective
    } else if let MemberInstructionDeliveryState::Blocked { reason } = delivery {
        MemberInstructionSlotState::Blocked { reason: *reason }
    } else if unborn {
        MemberInstructionSlotState::Pending {
            reason: MemberInstructionPendingReason::SessionUnborn,
        }
    } else if recorded.is_some_and(|view| view != desired)
        || (recorded.is_none()
            && (desired.effect == meerkat_core::InstructionEffect::Active
                || matches!(delivery, MemberInstructionDeliveryState::Owed { .. })))
    {
        // A slot the session's target does not name is recorded as Absent
        // for this member once its delivery landed: a snapshot leaves out a
        // record that does not concern its member.
        MemberInstructionSlotState::Pending {
            reason: MemberInstructionPendingReason::DeliveryOwed,
        }
    } else {
        MemberInstructionSlotState::Pending {
            reason: match lowering {
                meerkat_core::InstructionLowering::Unavailable => {
                    MemberInstructionPendingReason::LoweringUnavailable
                }
                // A model that lowers System rows only inside the leading
                // prefix takes the change at its next fresh run start too.
                meerkat_core::InstructionLowering::LeadingPrefixOnly
                | meerkat_core::InstructionLowering::MidConversation => {
                    MemberInstructionPendingReason::AwaitingRunStart
                }
            },
        }
    };
    MemberInstructionSlotStatus {
        slot: record.slot.clone(),
        desired,
        recorded,
        effective,
        state: state_of_slot,
    }
}

/// The lowering a member's slot status is answered with: the one the
/// member's session service read, and for a read that tells none (a
/// session without metadata, a service that cannot tell) the wire that
/// carries no entry. A status that answered such a slot "the next run"
/// would promise what the member may not get; the answer to the update
/// itself is the same for a lowering that was not read.
fn slot_status_lowering(
    read: Option<&meerkat_core::service::SessionInstructionRead>,
) -> meerkat_core::InstructionLowering {
    read.and_then(|read| read.lowering)
        .unwrap_or(meerkat_core::InstructionLowering::Unavailable)
}

// ---------------------------------------------------------------------------
// Replay
// ---------------------------------------------------------------------------

/// The machine signal that replays a committed record.
pub(crate) fn recover_operator_instruction_signal(
    committed: &crate::operator_instruction::OperatorInstructionCommittedEvent,
) -> mob_dsl::MobMachineSignal {
    let (target_kind, target_profile, target_member) = committed.target.machine_parts();
    mob_dsl::MobMachineSignal::RecoverOperatorInstruction {
        slot: committed.slot.machine_key(),
        revision: committed.revision.get(),
        effect: match committed.effect {
            meerkat_core::InstructionEffect::Absent => mob_dsl::InstructionEffect::Absent,
            meerkat_core::InstructionEffect::Active => mob_dsl::InstructionEffect::Active,
        },
        digest: committed
            .content_sha256
            .as_ref()
            .map(|digest| digest.as_str().to_owned())
            .unwrap_or_default(),
        body_bytes: committed.body_bytes,
        target_kind,
        target_profile,
        target_member: target_member.map(mob_dsl::AgentIdentity),
        generation: committed.generation,
    }
}

/// The machine signals that replay one delivery wave's recorded targets, for
/// the session each member is bound to at that point of the replay.
pub(crate) fn recover_member_instruction_target_signals(
    state: &mob_dsl::MobMachineState,
    recorded: &crate::operator_instruction::MemberInstructionTargetsRecordedEvent,
) -> Vec<mob_dsl::MobMachineSignal> {
    recorded
        .members
        .iter()
        .filter_map(|member| {
            let identity = mob_dsl::AgentIdentity::from_domain(&member.agent_identity);
            let session_id = state.member_session_bindings.get(&identity)?.clone();
            Some(mob_dsl::MobMachineSignal::RecordMemberInstructionTarget {
                agent_identity: identity,
                session_id,
                generation: member.generation,
            })
        })
        .collect()
}

/// The operator-instruction generation the mob had reached when its last
/// reset committed: the epoch replay sees only the records after that reset,
/// and a reset moves a generation it has past it. Zero for a journal with no
/// reset or no record before its last reset.
pub(crate) fn operator_instruction_generation_highwater(events: &[MobEvent]) -> u64 {
    let Some(last_reset) = events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
    else {
        return 0;
    };
    let mut generation = 0_u64;
    for event in &events[..=last_reset] {
        match &event.kind {
            MobEventKind::OperatorInstructionCommitted(committed) => {
                generation = generation.max(committed.generation);
            }
            MobEventKind::MobReset if generation > 0 => {
                generation = generation.saturating_add(1);
            }
            _ => {}
        }
    }
    generation
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
pub(super) mod tests {
    use super::*;
    use meerkat_core::{
        InstructionKey, InstructionNamespace, InstructionRecordDisposition,
        InstructionRecordReceipt, InstructionTargetRecordSlot, Session,
    };

    /// Settle the actual worker lane against the actor's published state.
    /// The caller supplies an earlier scope, either from another obligation
    /// or another preparation of the same obligation.
    #[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
    pub(in crate::runtime) fn check_preparation_settlement(
        handle: &MobHandle,
        identity: &AgentIdentity,
        earlier: RetryScope,
    ) {
        use crate::runtime::work_guard::WorkGuardCounter;

        let snapshot = handle.machine_state_watch_rx.borrow().clone();
        let current = RetryScope::before_preparation(&snapshot, identity).expect("owed");
        assert_ne!(earlier, current);
        let generation = snapshot
            .member_instruction_owed
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .copied()
            .expect("replacement obligation");
        for (scope, accepted) in [
            (Some(earlier), false),
            (None, false),
            (Some(current.clone()), true),
        ] {
            for failed in [false, true] {
                let shared = OperatorInstructionDeliveryShared::new(handle.mob_id().clone(), 1);
                let worker = OperatorInstructionDeliveryReconciler {
                    handle: handle.clone(),
                    shared,
                };
                let mut lanes = DeliveryLanes::default();
                assert!(lanes.in_flight.insert(identity.clone()));
                if !accepted {
                    // A stale diagnostic must not replace an existing one,
                    // even if the status read would hide the stale one.
                    current.report_failure(
                        &worker.shared,
                        &snapshot,
                        identity,
                        RetryFailure::new("new", "current failure"),
                    );
                }
                let answer = DeliveryAnswer::NotPrepared {
                    scope: scope.clone(),
                    failure: failed
                        .then(|| RetryFailure::new("snapshot_not_prepared", "read failed")),
                };
                let guards = WorkGuardCounter::new();
                let start = Instant::now();
                worker.settle(
                    (
                        (identity.clone(), answer),
                        guards.take("member_instruction_delivery"),
                    ),
                    &mut lanes,
                );
                assert!(lanes.in_flight.is_empty() && lanes.feeding.is_empty());
                assert_eq!(guards.reading().open, 0);
                assert_eq!(guards.reading().lost, 0);
                let diagnostic = worker.shared.last_failure(identity, &snapshot);
                if accepted {
                    let retry = lanes
                        .retry
                        .get(identity)
                        .expect("current preparation backs off");
                    assert_eq!(retry.scope.as_ref(), Some(&current));
                    assert_eq!(retry.owed_generation, generation);
                    assert!(retry.waits_on_session.is_none());
                    assert!(retry.next_attempt >= start + FIRST_RETRY_DELAY);
                    assert_eq!(diagnostic.as_deref(), failed.then_some("read failed"));
                } else {
                    assert!(
                        lanes.retry.is_empty(),
                        "stale preparation armed a timer: {scope:?}, failed={failed}"
                    );
                    assert_eq!(diagnostic.as_deref(), Some("current failure"));
                }
            }
        }
    }

    fn tone() -> InstructionSlot {
        InstructionSlot {
            namespace: InstructionNamespace::new("app.example").unwrap(),
            key: InstructionKey::new("tone").unwrap(),
        }
    }

    fn committed_row(
        cursor: u64,
        key: &str,
        revision: u64,
        body: Option<&str>,
        target: OperatorInstructionTarget,
        generation: u64,
    ) -> MobEvent {
        let slot = InstructionSlot {
            namespace: InstructionNamespace::new("app.example").unwrap(),
            key: InstructionKey::new(key).unwrap(),
        };
        MobEvent {
            cursor,
            timestamp: chrono::Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::OperatorInstructionCommitted(
                crate::operator_instruction::OperatorInstructionCommittedEvent {
                    slot,
                    revision: InstructionRevision::new(revision).unwrap(),
                    effect: if body.is_some() {
                        meerkat_core::InstructionEffect::Active
                    } else {
                        meerkat_core::InstructionEffect::Absent
                    },
                    content_sha256: body.map(InstructionContentDigest::for_body),
                    body_bytes: body.map_or(0, |body| body.len() as u64),
                    target,
                    generation,
                    body: body.map(str::to_owned),
                },
            ),
        }
    }

    fn member(name: &str) -> OperatorInstructionTarget {
        OperatorInstructionTarget::Member {
            agent_identity: AgentIdentity::from(name),
            include_forks: false,
        }
    }

    fn member_and_forks(name: &str) -> OperatorInstructionTarget {
        OperatorInstructionTarget::Member {
            agent_identity: AgentIdentity::from(name),
            include_forks: true,
        }
    }

    fn slot_key(key: &str) -> String {
        InstructionSlot {
            namespace: InstructionNamespace::new("app.example").unwrap(),
            key: InstructionKey::new(key).unwrap(),
        }
        .machine_key()
    }

    /// The stored form of a committed record and of a reset names what the
    /// storage doctor's census of a mob's totals reads without this crate
    /// (`meerkat_store::doctor::operator_instruction_mob_totals`): the
    /// kind's type tag, the slot, the effect and the body bytes.
    #[test]
    fn the_stored_rows_name_what_the_storage_doctor_counts() {
        let stored = |event: &MobEvent| -> serde_json::Value {
            serde_json::from_slice(
                &crate::event::encode_stored_mob_event(event).expect("the row encodes"),
            )
            .expect("the stored row is JSON")
        };
        let active = stored(&committed_row(
            4,
            "agent-a",
            1,
            Some("You are agent a."),
            member("a"),
            1,
        ));
        let kind = &active["event"]["kind"];
        assert_eq!(kind["type"], "operator_instruction_committed");
        assert_eq!(kind["slot"]["namespace"], "app.example");
        assert_eq!(kind["slot"]["key"], "agent-a");
        assert_eq!(kind["effect"], "active");
        assert_eq!(kind["body_bytes"], 16);
        let revoked = stored(&committed_row(5, "agent-a", 2, None, member("a"), 2));
        assert_eq!(revoked["event"]["kind"]["effect"], "absent");
        assert_eq!(revoked["event"]["kind"]["body_bytes"], 0);
        let reset = stored(&MobEvent {
            cursor: 6,
            timestamp: chrono::Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::MobReset,
        });
        assert_eq!(reset["event"]["kind"]["type"], "mob_reset");
    }

    /// The body store holds the shared records' bodies and only locates the
    /// member-targeted ones: a member's body is read from its journal row
    /// for that member's snapshot, a revoked or superseded body is gone, a
    /// record that becomes shared is held, and a body is never served at
    /// another digest than the one asked for.
    #[test]
    fn the_body_store_holds_shared_bodies_and_locates_member_bodies() {
        let shared = "Answer formally.";
        let own_a = "You are agent a. ".repeat(64);
        let own_b_first = "You are agent b.";
        let own_b = "You are agent b, revised.";
        let journal = vec![
            committed_row(
                3,
                "tone",
                1,
                Some(shared),
                OperatorInstructionTarget::Mob,
                1,
            ),
            committed_row(5, "agent-a", 1, Some(&own_a), member("a"), 2),
            committed_row(6, "agent-b", 1, Some(own_b_first), member("b"), 3),
            committed_row(9, "agent-b", 2, Some(own_b), member("b"), 4),
            committed_row(11, "agent-c", 1, Some("You are agent c."), member("c"), 5),
            committed_row(12, "agent-c", 2, None, member("c"), 6),
        ];
        let bodies = OperatorInstructionBodies::from_events(&journal);
        assert_eq!(
            bodies.held_body_bytes(),
            shared.len(),
            "only the shared record's body is in memory"
        );
        let digest = |body: &str| InstructionContentDigest::for_body(body).as_str().to_owned();
        // The shared body is served without a journal.
        assert_eq!(
            bodies.body(&slot_key("tone"), &digest(shared), None),
            Some(shared)
        );
        // A member's body needs its journal row, and is served at its
        // current digest only.
        assert_eq!(
            bodies.body(&slot_key("agent-a"), &digest(&own_a), None),
            None
        );
        assert_eq!(
            bodies.body(&slot_key("agent-a"), &digest(&own_a), Some(&journal)),
            Some(own_a.as_str())
        );
        assert_eq!(
            bodies.body(&slot_key("agent-b"), &digest(own_b), Some(&journal)),
            Some(own_b)
        );
        assert_eq!(
            bodies.body(&slot_key("agent-b"), &digest(own_b_first), Some(&journal)),
            None,
            "a superseded body is not served"
        );
        assert_eq!(
            bodies.body(
                &slot_key("agent-c"),
                &digest("You are agent c."),
                Some(&journal)
            ),
            None,
            "a revoked record keeps no body"
        );

        // The rows one member's snapshot reads are its own Active records'.
        let mut state = mob_dsl::MobMachineState::default();
        for (key, body, target) in [("agent-a", own_a.as_str(), "a"), ("agent-b", own_b, "b")] {
            let key = slot_key(key);
            state.operator_instruction_revision.insert(key.clone(), 1);
            state
                .operator_instruction_effect
                .insert(key.clone(), mob_dsl::InstructionEffect::Active);
            state
                .operator_instruction_digest
                .insert(key.clone(), digest(body));
            state
                .operator_instruction_target_kind
                .insert(key.clone(), mob_dsl::InstructionTargetKind::Member);
            state.operator_instruction_target_member.insert(
                key,
                mob_dsl::AgentIdentity::from_domain(&AgentIdentity::from(target)),
            );
        }
        let reads = bodies.member_journal_reads(&state, &AgentIdentity::from("b"), None);
        assert_eq!(
            reads,
            vec![(slot_key("agent-b"), digest(own_b), 9)],
            "member b reads its own row, at the cursor of its current revision"
        );
        assert!(
            bodies
                .member_journal_reads(&state, &AgentIdentity::from("z"), None)
                .is_empty(),
            "a member without a record of its own reads no row"
        );
        let for_b = bodies.for_member(vec![(slot_key("agent-b"), digest(own_b), Arc::from(own_b))]);
        assert_eq!(
            for_b.body(&slot_key("agent-b"), &digest(own_b), None),
            Some(own_b)
        );
        assert_eq!(
            for_b.body(&slot_key("tone"), &digest(shared), None),
            Some(shared)
        );
        assert_eq!(
            for_b.body(&slot_key("agent-a"), &digest(&own_a), Some(&journal)),
            None,
            "member b's bodies carry no other member's"
        );
        assert_eq!(for_b.held_body_bytes(), shared.len() + own_b.len());

        // A member's record that becomes a shared record is held; a reset
        // epoch starts empty.
        let mut retargeted = journal.clone();
        retargeted.push(committed_row(
            13,
            "agent-a",
            2,
            Some(&own_a),
            OperatorInstructionTarget::Mob,
            7,
        ));
        assert_eq!(
            OperatorInstructionBodies::from_events(&retargeted).held_body_bytes(),
            shared.len() + own_a.len()
        );
        let mut reset = journal;
        reset.push(MobEvent {
            cursor: 20,
            timestamp: chrono::Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::MobReset,
        });
        let after_reset = OperatorInstructionBodies::from_events(&reset);
        assert_eq!(after_reset.held_body_bytes(), 0);
        assert_eq!(
            after_reset.body(&slot_key("tone"), &digest(shared), Some(&reset)),
            None
        );
    }

    /// A placed member's host answer reads like a local session's: a record
    /// settles it, and so does a refusal no retry changes; a member host that
    /// does not serve the record, a governed one (the record needs prepared
    /// authorization) and a record too large for the comms frame block the
    /// member `member_host_unsupported`; another incarnation on the host, any
    /// other refusal and a round trip that did not land leave it owed and
    /// are retried.
    #[test]
    fn a_placed_members_host_answer_settles_blocks_or_retries() {
        let identity = AgentIdentity::from("placed");
        let session_id = SessionId::new();
        let classify = |result| classify_placed_delivery_result(&identity, &session_id, 3, result);
        assert!(matches!(
            classify(Ok(InstructionRecordReceipt {
                disposition: InstructionRecordDisposition::Recorded,
                target_generation: 3,
            })),
            DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Recorded {
                generation: 3,
                ..
            })
        ));
        for (failure, expected) in [
            (
                PlacedInstructionFailure::HostUnsupported,
                mob_dsl::MemberInstructionBlock::MemberHostUnsupported,
            ),
            (
                PlacedInstructionFailure::Refused(
                    InstructionSetErrorCode::PreparedAuthorizationRequired,
                ),
                mob_dsl::MemberInstructionBlock::MemberHostUnsupported,
            ),
            (
                PlacedInstructionFailure::Oversized { bytes: 1_100_000 },
                mob_dsl::MemberInstructionBlock::MemberHostUnsupported,
            ),
            (
                PlacedInstructionFailure::Refused(InstructionSetErrorCode::OwnedBySession),
                mob_dsl::MemberInstructionBlock::OwnedBySession,
            ),
            (
                PlacedInstructionFailure::Refused(InstructionSetErrorCode::OwnedByOtherMob),
                mob_dsl::MemberInstructionBlock::OwnedByOtherMob,
            ),
            (
                PlacedInstructionFailure::Refused(InstructionSetErrorCode::SlotManagedByActivation),
                mob_dsl::MemberInstructionBlock::SlotManagedByActivation,
            ),
            // A member host answers `durability_unavailable` only when its
            // session service keeps no durable document: a permanent
            // condition of that host, so the member is blocked, not
            // retried.
            (
                PlacedInstructionFailure::Refused(InstructionSetErrorCode::DurabilityUnavailable),
                mob_dsl::MemberInstructionBlock::DurabilityUnavailable,
            ),
        ] {
            assert!(
                matches!(
                    classify(Err(failure)),
                    DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Blocked {
                        generation: 3,
                        block,
                        ..
                    }) if block == expected
                ),
                "{expected:?}"
            );
        }
        for failure in [
            PlacedInstructionFailure::Stale,
            PlacedInstructionFailure::Refused(InstructionSetErrorCode::MalformedInstructionHistory),
            PlacedInstructionFailure::Failed(MobError::Internal(
                "the round trip timed out".to_string(),
            )),
        ] {
            assert!(matches!(classify(Err(failure)), DeliveryResult::Retry(_)));
        }
    }

    /// A local session's answer blocks the member for a cause no retry
    /// changes: the three refusals an operator has to clear (the session,
    /// another mob or an activation owns the target or a slot), and a
    /// service that keeps no durable session document
    /// (`durability_unavailable`, which only such a service answers). Every
    /// other failure leaves the member owed and is retried: a store error of
    /// a durable service among them.
    #[test]
    fn a_local_sessions_answer_blocks_on_the_owner_refusals_and_a_service_without_documents() {
        use meerkat_core::service::{SessionError, SessionInstructionError};
        let identity = AgentIdentity::from("member");
        let session_id = SessionId::new();
        let classify = |result| classify_delivery_result(&identity, &session_id, 3, result);
        for (failure, expected) in [
            (
                SessionInstructionError::Refused(InstructionWriteError::OwnedBySession),
                mob_dsl::MemberInstructionBlock::OwnedBySession,
            ),
            (
                SessionInstructionError::Refused(InstructionWriteError::OwnedByOtherMob),
                mob_dsl::MemberInstructionBlock::OwnedByOtherMob,
            ),
            (
                SessionInstructionError::Refused(InstructionWriteError::SlotManagedByActivation {
                    slot: tone(),
                }),
                mob_dsl::MemberInstructionBlock::SlotManagedByActivation,
            ),
            (
                SessionInstructionError::DurabilityUnavailable,
                mob_dsl::MemberInstructionBlock::DurabilityUnavailable,
            ),
        ] {
            assert!(
                matches!(
                    classify(Err(failure)),
                    DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Blocked {
                        generation: 3,
                        block,
                        ..
                    }) if block == expected
                ),
                "{expected:?}"
            );
        }
        // Every one of them is tried again. Only a session that is not there
        // is one a member that is not loaded waits for its wake on: the
        // failure names that session.
        for (failure, absent) in [
            (
                SessionInstructionError::Session(SessionError::NotFound {
                    id: session_id.clone(),
                }),
                true,
            ),
            (
                SessionInstructionError::Session(SessionError::Store(Box::new(
                    std::io::Error::other("the session store is unavailable"),
                ))),
                false,
            ),
            (
                SessionInstructionError::Refused(InstructionWriteError::OwnedByMob),
                false,
            ),
        ] {
            let shown = failure.to_string();
            match classify(Err(failure)) {
                DeliveryResult::Retry(retry) => {
                    assert_eq!(
                        retry.absent_session,
                        absent.then(|| session_id.clone()),
                        "{shown}"
                    );
                }
                DeliveryResult::Settled(_) => panic!("{shown} leaves the member owed"),
            }
        }
    }

    /// A member's retry stands for the obligation it was armed for until the
    /// member wakes: one a scan saw not Live starts over when it is Live
    /// again, so the mob tries its record at once. A member that stayed
    /// Live keeps its back-off, and another obligation starts over.
    #[test]
    fn a_members_retry_starts_over_when_it_wakes() {
        let armed = || RetryState {
            scope: None,
            owed_generation: 4,
            delay: FIRST_RETRY_DELAY,
            next_attempt: Instant::now(),
            seen_not_live: false,
            waits_on_session: None,
        };
        // Live all along: the back-off stands.
        let mut retry = armed();
        assert!(retry_stands(&mut retry, Some(4), true, None));
        assert!(retry_stands(&mut retry, Some(4), true, None));
        // Dormant or waking, then Live again: it starts over.
        let mut retry = armed();
        assert!(retry_stands(&mut retry, Some(4), false, None));
        assert!(retry_stands(&mut retry, Some(4), false, None));
        assert!(!retry_stands(&mut retry, Some(4), true, None));
        // Another obligation, or none, starts over whatever the residency.
        assert!(!retry_stands(&mut armed(), Some(5), true, None));
        assert!(!retry_stands(&mut armed(), None, false, None));
    }

    fn retry_scope() -> RetryScope {
        RetryScope::Prepared {
            nonce: "attempt".into(),
            owed_generation: 4,
        }
    }

    /// A record that waits for its member's wake is due on no clock. It
    /// stands while the member is not Live, bound to the session that
    /// answered and owed the same generation; the member's wake, another
    /// session or another generation starts it over, and a member no longer
    /// owed keeps no wait.
    #[test]
    fn a_record_that_waits_for_the_wake_starts_over_on_a_fact_only() {
        let member = AgentIdentity::from("member");
        let session = mob_dsl::SessionId::from_domain(&SessionId::new());
        let other = mob_dsl::SessionId::from_domain(&SessionId::new());
        let owed = BTreeMap::from([(member.clone(), 4_u64)]);
        let waiting = || {
            let mut retry = BTreeMap::new();
            wait_for_wake(&mut retry, &owed, &member, session.clone(), retry_scope());
            retry.remove(&member).expect("the member's record waits")
        };
        // The member sleeps on the session that answered: the wait stands,
        // scan after scan.
        let mut retry = waiting();
        assert_eq!(retry.waits_on_session.as_ref(), Some(&session));
        assert!(retry_stands(&mut retry, Some(4), false, Some(&session)));
        assert!(retry_stands(&mut retry, Some(4), false, Some(&session)));
        // The member is Live: it starts over, and is tried at once.
        assert!(!retry_stands(&mut retry, Some(4), true, Some(&session)));
        assert!(!retry_stands(&mut waiting(), Some(4), true, Some(&session)));
        // Another session, no session, another generation or no obligation:
        // it starts over.
        assert!(!retry_stands(&mut waiting(), Some(4), false, Some(&other)));
        assert!(!retry_stands(&mut waiting(), Some(4), false, None));
        assert!(!retry_stands(
            &mut waiting(),
            Some(5),
            false,
            Some(&session)
        ));
        assert!(!retry_stands(&mut waiting(), None, false, Some(&session)));
        // A member that is no longer owed keeps no wait.
        let mut retry = BTreeMap::new();
        wait_for_wake(
            &mut retry,
            &BTreeMap::new(),
            &member,
            session.clone(),
            retry_scope(),
        );
        assert!(retry.is_empty());
        // An attempt that is backed off is on its clock again.
        let mut retry = BTreeMap::new();
        wait_for_wake(&mut retry, &owed, &member, session, retry_scope());
        back_off(&mut retry, &owed, &member, None);
        assert!(
            retry
                .get(&member)
                .expect("the retry is armed")
                .waits_on_session
                .is_none()
        );
    }

    /// A record that waits for its member's wake sets no scan. With nothing
    /// else to retry the next scan is the safety interval away: the wait's
    /// own `next_attempt` is the moment it was armed, and a scan that
    /// counted it would be due at the debounce, for as long as the record
    /// waits. A retry on its back-off still sets the next scan, beside a
    /// waiting record too.
    #[test]
    fn a_record_that_waits_for_the_wake_sets_no_scan() {
        let waiting = AgentIdentity::from("waiting");
        let retried = AgentIdentity::from("retried");
        let session = mob_dsl::SessionId::from_domain(&SessionId::new());
        let owed = BTreeMap::from([(waiting.clone(), 4_u64), (retried.clone(), 4_u64)]);
        let safety = crate::runtime::RECONCILE_SAFETY_INTERVAL;

        // Nothing to retry: the safety interval.
        assert_eq!(next_scan_in(&BTreeMap::new(), Instant::now()), safety);

        // A record that waits, and nothing else: still the safety interval.
        let mut retry = BTreeMap::new();
        wait_for_wake(&mut retry, &owed, &waiting, session, retry_scope());
        assert_eq!(
            next_scan_in(&retry, Instant::now()),
            safety,
            "a waiting record is on no clock and sets no scan"
        );

        // A retry on its back-off beside it sets the next scan.
        back_off(&mut retry, &owed, &retried, None);
        let due = next_scan_in(&retry, Instant::now());
        assert!(
            (SCAN_DEBOUNCE..=FIRST_RETRY_DELAY).contains(&due),
            "the back-off's first delay sets the next scan: {due:?}"
        );
    }

    struct LevelCaptureGuard {
        _default: tracing::subscriber::DefaultGuard,
        _anchor: tracing::Dispatch,
    }

    /// The level of every event emitted on this thread while the guard
    /// lives.
    fn capture_levels() -> (
        Arc<std::sync::Mutex<Vec<tracing::Level>>>,
        LevelCaptureGuard,
    ) {
        use tracing_subscriber::layer::SubscriberExt as _;

        struct Levels(Arc<std::sync::Mutex<Vec<tracing::Level>>>);

        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Levels {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _ctx: tracing_subscriber::layer::Context<'_, S>,
            ) {
                self.0
                    .lock()
                    .expect("captured levels lock")
                    .push(*event.metadata().level());
            }
        }

        // With a single registered dispatch, tracing-core 0.1.36 can cache
        // the first caller's thread-local interest for every thread. Keep
        // two registered for the capture, as in the owned retirement tests.
        let anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let levels = Arc::new(std::sync::Mutex::new(Vec::new()));
        let guard = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(Levels(Arc::clone(&levels))),
        );
        (
            levels,
            LevelCaptureGuard {
                _default: guard,
                _anchor: anchor,
            },
        )
    }

    #[test]
    fn instruction_log_capture_survives_an_unsubscribed_warning_on_another_thread() {
        fn warn_once() {
            let shared = OperatorInstructionDeliveryShared::new(MobId::from("capture"), 1);
            shared
                .record_failure(
                    &AgentIdentity::from("member"),
                    RetryFailure::new("durability_unavailable", "failed write"),
                )
                .expect("first failure warns");
        }

        let (levels, _guard) = capture_levels();
        std::thread::spawn(|| {
            warn_once();
            tracing::callsite::rebuild_interest_cache();
        })
        .join()
        .expect("the other warning completed");
        warn_once();
        assert_eq!(
            *levels.lock().expect("captured levels lock"),
            vec![tracing::Level::WARN]
        );
    }

    /// A record that waits for its member's wake is no failure. It is kept
    /// for the status read with words that say what it waits for, and it is
    /// reported once, at INFO, never as a warning. The same answer from a
    /// member the mob goes on trying is a failure, and warns.
    #[test]
    fn a_record_that_waits_for_the_wake_is_reported_as_waiting_not_as_failed() {
        let mob_id = MobId::from("a-mob");
        let shared = OperatorInstructionDeliveryShared::new(mob_id.clone(), 1);
        let member = AgentIdentity::from("member");
        let absent = || RetryFailure {
            class: "SESSION_NOT_FOUND".to_string(),
            text: "session not found: a-session".to_string(),
            absent_session: Some(SessionId::new()),
            scope: None,
        };
        let line = |standing| {
            Some(MemberFailureWarning {
                mob_id: mob_id.clone(),
                agent_identity: member.clone(),
                class: "SESSION_NOT_FOUND".to_string(),
                standing,
            })
        };
        let (levels, _guard) = capture_levels();
        let logged = || levels.lock().expect("captured levels lock").clone();

        assert_eq!(
            shared.record_wait_for_wake(&member, absent()),
            line(FailureStanding::WaitsForWake)
        );
        assert_eq!(shared.record_wait_for_wake(&member, absent()), None);
        assert_eq!(logged(), vec![tracing::Level::INFO]);
        let shown = shared
            .last_failure(&member, &mob_dsl::MobMachineState::default())
            .expect("the wait is kept for the status read");
        assert!(
            shown.contains("waits for the member's wake")
                && shown.contains("session not found: a-session"),
            "{shown}"
        );

        // The same class from a member the mob goes on trying is a failure.
        assert_eq!(
            shared.record_failure(&member, absent()),
            line(FailureStanding::Retried)
        );
        assert_eq!(
            shared
                .last_failure(&member, &mob_dsl::MobMachineState::default())
                .as_deref(),
            Some("session not found: a-session")
        );
        assert_eq!(logged(), vec![tracing::Level::INFO, tracing::Level::WARN]);

        // A record that landed after waiting is one more INFO line.
        assert_eq!(
            shared.record_wait_for_wake(&member, absent()),
            line(FailureStanding::WaitsForWake)
        );
        shared.clear_failure(&member, true);
        assert_eq!(
            shared.last_failure(&member, &mob_dsl::MobMachineState::default()),
            None
        );
        assert_eq!(
            logged(),
            vec![
                tracing::Level::INFO,
                tracing::Level::WARN,
                tracing::Level::INFO,
                tracing::Level::INFO
            ]
        );
    }

    /// A member's failure is warned once: at its first failure, and again
    /// only when the failure's class changes or after a record landed. A
    /// retry that fails the same way keeps the last failure for the status
    /// read and does not warn, so a failure that lasts (a session store
    /// that stays unavailable) is one warning, not one per retry.
    /// The warning names the mob, the member and the class; the class is
    /// the closed code as hosts read it.
    #[test]
    fn a_members_failure_warns_at_first_and_when_its_class_changes() {
        let mob_id = MobId::from("a-mob");
        let shared = OperatorInstructionDeliveryShared::new(mob_id.clone(), 1);
        let member = AgentIdentity::from("member");
        let other = AgentIdentity::from("other");
        let store = record_failure_class(&SessionInstructionError::DurabilityUnavailable);
        assert_eq!(store, "durability_unavailable");
        assert_eq!(
            refusal_class(InstructionSetErrorCode::OwnedByMob),
            "owned_by_mob"
        );
        let warning = |agent_identity: &AgentIdentity, class: &str| {
            Some(MemberFailureWarning {
                mob_id: mob_id.clone(),
                agent_identity: agent_identity.clone(),
                class: class.to_string(),
                standing: FailureStanding::Retried,
            })
        };
        assert_eq!(
            shared.record_failure(&member, RetryFailure::new(store.clone(), "first")),
            warning(&member, &store)
        );
        assert_eq!(
            shared.record_failure(&member, RetryFailure::new(store.clone(), "second")),
            None
        );
        assert_eq!(
            shared
                .last_failure(&member, &mob_dsl::MobMachineState::default())
                .as_deref(),
            Some("second")
        );
        // Another member's first failure warns on its own.
        assert_eq!(
            shared.record_failure(&other, RetryFailure::new(store.clone(), "first")),
            warning(&other, &store)
        );
        // Another class warns; the same class again does not.
        assert_eq!(
            shared.record_failure(&member, RetryFailure::new("timed_out", "third")),
            warning(&member, "timed_out")
        );
        assert_eq!(
            shared.record_failure(&member, RetryFailure::new("timed_out", "fourth")),
            None
        );
        // A record that landed ends the failure: the next one warns again.
        shared.clear_failure(&member, true);
        assert_eq!(
            shared.last_failure(&member, &mob_dsl::MobMachineState::default()),
            None
        );
        assert_eq!(
            shared.record_failure(&member, RetryFailure::new("timed_out", "fifth")),
            warning(&member, "timed_out")
        );
        assert_eq!(
            shared
                .last_failure(&other, &mob_dsl::MobMachineState::default())
                .as_deref(),
            Some("first")
        );
    }

    #[test]
    fn only_an_exact_generation_receipt_settles_a_local_or_placed_instruction() {
        let identity = AgentIdentity::from("member");
        let session_id = SessionId::new();
        for disposition in [
            InstructionRecordDisposition::Recorded,
            InstructionRecordDisposition::AlreadyRecorded,
        ] {
            for (target_generation, mismatch) in [
                (1, Some("session_generation_below_delivery")),
                (2, None),
                (3, Some("session_generation_above_mob")),
            ] {
                let receipt = InstructionRecordReceipt {
                    disposition,
                    target_generation,
                };
                for result in [
                    classify_delivery_result(&identity, &session_id, 2, Ok(receipt)),
                    classify_placed_delivery_result(&identity, &session_id, 2, Ok(receipt)),
                ] {
                    match (result, mismatch) {
                        (DeliveryResult::Retry(failure), Some(class)) => {
                            assert_eq!(failure.class, class);
                            assert_eq!(failure.absent_session, None);
                            assert!(
                                failure
                                    .text
                                    .contains(&format!("generation {target_generation}"))
                            );
                        }
                        (
                            DeliveryResult::Settled(MemberInstructionDeliveryOutcome::Recorded {
                                agent_identity,
                                session_id: recorded_session,
                                generation,
                            }),
                            None,
                        ) => {
                            assert_eq!(agent_identity, identity);
                            assert_eq!(recorded_session, session_id);
                            assert_eq!(generation, receipt.target_generation);
                        }
                        _ => panic!("unexpected delivery outcome for {receipt:?}"),
                    }
                }
            }
        }
    }

    /// A slot the member's session recorded as desired but not yet in effect
    /// says what it waits for: a model that cannot carry operator
    /// instructions, one that lowers them only inside the leading System
    /// prefix, or the next fresh run start.
    #[test]
    fn a_recorded_slot_waiting_on_its_lowering_says_why() {
        let identity = AgentIdentity::from("member");
        let mut session = Session::new();
        session
            .record_instruction_target(InstructionTargetRecord {
                mob_id: "mob".to_string(),
                agent_identity: "member".to_string(),
                generation: 1,
                slots: vec![InstructionTargetRecordSlot {
                    slot: tone(),
                    revision: InstructionRevision::new(1).unwrap(),
                    body: Some("Be brief.".to_string()),
                }],
            })
            .expect("the snapshot records");
        let read = SessionInstructionRead {
            target: session
                .instruction_target_state()
                .expect("the target reads"),
            effective: meerkat_core::effective_operator_instructions(
                session.id(),
                session.messages(),
            )
            .expect("nothing is in effect yet"),
            lowering: None,
        };
        let record = OperatorInstructionRecordStatus {
            slot: tone(),
            revision: InstructionRevision::new(1).unwrap(),
            effect: meerkat_core::InstructionEffect::Active,
            target: OperatorInstructionTarget::Mob,
            content_sha256: None,
            body_bytes: Some(9),
        };
        for (lowering, reason) in [
            (
                meerkat_core::InstructionLowering::Unavailable,
                MemberInstructionPendingReason::LoweringUnavailable,
            ),
            (
                meerkat_core::InstructionLowering::LeadingPrefixOnly,
                MemberInstructionPendingReason::AwaitingRunStart,
            ),
            (
                meerkat_core::InstructionLowering::MidConversation,
                MemberInstructionPendingReason::AwaitingRunStart,
            ),
        ] {
            let status = member_slot_status(
                &record,
                &identity,
                "worker",
                None,
                Some(&read),
                &MemberInstructionDeliveryState::Current,
                false,
                lowering,
            );
            assert_eq!(
                status.state,
                MemberInstructionSlotState::Pending { reason },
                "{lowering:?}"
            );
        }
    }

    /// A session read that tells no lowering (a session without metadata, a
    /// service that cannot tell) is answered as a wire that carries no
    /// entry: the status promises no next run the member may not get, as the
    /// answer to the update itself does. A read lowering is answered as it
    /// reads.
    #[test]
    fn a_recorded_slot_whose_lowering_was_not_read_promises_no_next_run() {
        let identity = AgentIdentity::from("member");
        let mut session = Session::new();
        session
            .record_instruction_target(InstructionTargetRecord {
                mob_id: "mob".to_string(),
                agent_identity: "member".to_string(),
                generation: 1,
                slots: vec![InstructionTargetRecordSlot {
                    slot: tone(),
                    revision: InstructionRevision::new(1).unwrap(),
                    body: Some("Be brief.".to_string()),
                }],
            })
            .expect("the snapshot records");
        let read_with = |lowering| SessionInstructionRead {
            target: session
                .instruction_target_state()
                .expect("the target reads"),
            effective: meerkat_core::effective_operator_instructions(
                session.id(),
                session.messages(),
            )
            .expect("nothing is in effect yet"),
            lowering,
        };
        let record = OperatorInstructionRecordStatus {
            slot: tone(),
            revision: InstructionRevision::new(1).unwrap(),
            effect: meerkat_core::InstructionEffect::Active,
            target: OperatorInstructionTarget::Mob,
            content_sha256: None,
            body_bytes: Some(9),
        };
        for (lowering, reason) in [
            (None, MemberInstructionPendingReason::LoweringUnavailable),
            (
                Some(meerkat_core::InstructionLowering::Unavailable),
                MemberInstructionPendingReason::LoweringUnavailable,
            ),
            (
                Some(meerkat_core::InstructionLowering::LeadingPrefixOnly),
                MemberInstructionPendingReason::AwaitingRunStart,
            ),
            (
                Some(meerkat_core::InstructionLowering::MidConversation),
                MemberInstructionPendingReason::AwaitingRunStart,
            ),
        ] {
            let read = read_with(lowering);
            let status = member_slot_status(
                &record,
                &identity,
                "worker",
                None,
                Some(&read),
                &MemberInstructionDeliveryState::Current,
                false,
                slot_status_lowering(Some(&read)),
            );
            assert_eq!(
                status.state,
                MemberInstructionSlotState::Pending { reason },
                "a read whose lowering is {lowering:?}"
            );
        }
    }

    /// A fork-derived member's snapshot holds the shared records, its own
    /// and the records written for its fork lineage root and its forks,
    /// with their bodies read from the root's journal rows; a record for
    /// the root alone, a record for another member and its forks, and a
    /// record for the fork between are not in it. The count of a record's
    /// members follows the same lineage.
    #[test]
    fn a_forks_snapshot_holds_its_roots_records_for_forks() {
        let shared = "Answer formally.";
        let family = "Sign as the family of a.";
        let root_alone = "Only a reads this.";
        let between = "Only b reads this.";
        let other = "The family of z signs otherwise.";
        let own = "You are the fork c.";
        let journal = vec![
            committed_row(
                3,
                "tone",
                1,
                Some(shared),
                OperatorInstructionTarget::Mob,
                1,
            ),
            committed_row(4, "family", 1, Some(family), member_and_forks("a"), 2),
            committed_row(5, "root-alone", 1, Some(root_alone), member("a"), 3),
            committed_row(6, "between", 1, Some(between), member_and_forks("b"), 4),
            committed_row(7, "other", 1, Some(other), member_and_forks("z"), 5),
            committed_row(8, "own", 1, Some(own), member("c"), 6),
        ];
        let bodies = OperatorInstructionBodies::from_events(&journal);
        assert_eq!(
            bodies.held_body_bytes(),
            shared.len(),
            "a record for a member and its forks is located, never held"
        );
        let digest = |body: &str| InstructionContentDigest::for_body(body).as_str().to_owned();
        let dsl = |name: &str| mob_dsl::AgentIdentity::from_domain(&AgentIdentity::from(name));
        let mut state = mob_dsl::MobMachineState {
            operator_instruction_generation: 6,
            ..Default::default()
        };
        for event in &journal {
            let MobEventKind::OperatorInstructionCommitted(committed) = &event.kind else {
                unreachable!("the journal holds committed records only");
            };
            let key = committed.slot.machine_key();
            let (kind, profile, member) = committed.target.machine_parts();
            state.operator_instruction_revision.insert(key.clone(), 1);
            state
                .operator_instruction_effect
                .insert(key.clone(), mob_dsl::InstructionEffect::Active);
            state.operator_instruction_digest.insert(
                key.clone(),
                committed
                    .content_sha256
                    .as_ref()
                    .expect("an Active record has a digest")
                    .as_str()
                    .to_owned(),
            );
            state
                .operator_instruction_target_kind
                .insert(key.clone(), kind);
            if !profile.is_empty() {
                state
                    .operator_instruction_target_profile
                    .insert(key.clone(), profile);
            }
            if let Some(member) = member {
                state
                    .operator_instruction_target_member
                    .insert(key, dsl(&member));
            }
        }
        // a is the root; b is a fork of a; c is a fork of b, so its root is
        // a too.
        for (name, generation) in [("a", 1), ("b", 1), ("c", 1)] {
            let identity = AgentIdentity::from(name);
            state.identity_to_runtime.insert(
                dsl(name),
                mob_dsl::AgentRuntimeId::from_domain(&crate::ids::AgentRuntimeId::new(
                    identity,
                    crate::ids::Generation::new(generation),
                )),
            );
            state
                .member_profile_names
                .insert(dsl(name), "worker".to_string());
        }
        state.member_instruction_lineage.insert(dsl("b"), dsl("a"));
        state.member_instruction_lineage.insert(dsl("c"), dsl("a"));
        let c = AgentIdentity::from("c");
        let root = member_lineage_root(&state, &c);
        assert_eq!(root, Some(AgentIdentity::from("a")));
        assert_eq!(
            fork_lineage_root(&state, &AgentIdentity::from("b"), &AgentIdentity::from("d")),
            Some(AgentIdentity::from("a")),
            "a fork of a fork records the first member"
        );
        assert_eq!(
            fork_lineage_root(&state, &AgentIdentity::from("b"), &AgentIdentity::from("a")),
            None,
            "a name seated as a fork of its own fork family has no lineage"
        );

        let mut reads = bodies.member_journal_reads(&state, &c, root.as_ref());
        reads.sort();
        assert_eq!(
            reads,
            vec![
                (slot_key("family"), digest(family), 4),
                (slot_key("own"), digest(own), 8),
            ],
            "the fork reads its own row and its root's row for forks"
        );
        assert_eq!(
            bodies.member_journal_reads(&state, &c, None),
            vec![(slot_key("own"), digest(own), 8)],
            "without a lineage the member reads its own row only"
        );

        let record = member_instruction_record(
            &state,
            &bodies,
            Some(&journal),
            &MobId::from("mob"),
            &c,
            "worker",
            root.as_ref(),
        )
        .expect("the fork's snapshot");
        let slots: Vec<(String, Option<&str>)> = record
            .slots
            .iter()
            .map(|slot| (slot.slot.key.to_string(), slot.body.as_deref()))
            .collect();
        assert_eq!(
            slots,
            vec![
                ("family".to_string(), Some(family)),
                ("own".to_string(), Some(own)),
                ("tone".to_string(), Some(shared)),
            ],
            "the shared record, the fork's own and its root's record for forks, nothing else"
        );
        let plain = member_instruction_record(
            &state,
            &bodies,
            Some(&journal),
            &MobId::from("mob"),
            &c,
            "worker",
            None,
        )
        .expect("the snapshot of a member that is not fork-derived");
        assert!(
            plain
                .slots
                .iter()
                .all(|slot| slot.slot.key.as_str() != "family"),
            "a member with no lineage is not under another member's record for forks"
        );

        assert_eq!(
            matched_members(&state, &slot_key("family")),
            3,
            "the root and both forks of its family"
        );
        assert_eq!(
            matched_members(&state, &slot_key("between")),
            1,
            "a record for a fork and its forks selects that fork only"
        );
        assert_eq!(matched_members(&state, &slot_key("root-alone")), 1);
        assert_eq!(
            matched_members(&state, &slot_key("other")),
            0,
            "nobody of that name or family is seated"
        );
        assert_eq!(matched_members(&state, &slot_key("tone")), 3);
    }

    /// The widest snapshot names the member whose snapshot a refused write
    /// would fill and what it is made of. A member with 64 records of its
    /// own beside another member's first record for forks names both: the
    /// record for forks counts in the other member's snapshot. Bytes are
    /// counted over the Active records the same way.
    #[test]
    fn the_widest_snapshot_names_the_full_member_and_the_member_whose_forks_count() {
        let dsl = |name: &str| mob_dsl::AgentIdentity::from_domain(&AgentIdentity::from(name));
        let mut state = mob_dsl::MobMachineState::default();
        for index in 0..64 {
            let key = slot_key(&format!("own-{index}"));
            state
                .operator_instruction_target_kind
                .insert(key.clone(), mob_dsl::InstructionTargetKind::Member);
            state
                .operator_instruction_target_member
                .insert(key.clone(), dsl("b"));
            state
                .operator_instruction_effect
                .insert(key.clone(), mob_dsl::InstructionEffect::Active);
            state.operator_instruction_body_bytes.insert(key, 10);
        }
        let shared = slot_key("tone");
        state
            .operator_instruction_target_kind
            .insert(shared.clone(), mob_dsl::InstructionTargetKind::Mob);
        state
            .operator_instruction_effect
            .insert(shared.clone(), mob_dsl::InstructionEffect::Active);
        state.operator_instruction_body_bytes.insert(shared, 7);

        // The first record for a and its forks: b's snapshot would hold it
        // were b seated as a fork of a.
        let widest = widest_snapshot_slots_after_write(
            &state,
            &slot_key("family"),
            mob_dsl::InstructionTargetKind::MemberAndForks,
            Some("a"),
        )
        .expect("member-targeted records name members");
        assert_eq!(
            widest,
            WidestSnapshot {
                member: "b".to_string(),
                shared: 1,
                own: 64,
                forks_of: Some("a".to_string()),
                from_forks: 1,
            }
        );
        assert_eq!(widest.total(), 66);

        // The same record for a alone passes nothing to forks: the widest
        // snapshot is b's own.
        let widest = widest_snapshot_slots_after_write(
            &state,
            &slot_key("family"),
            mob_dsl::InstructionTargetKind::Member,
            Some("a"),
        )
        .expect("member-targeted records name members");
        assert_eq!(
            (
                widest.member.as_str(),
                widest.forks_of.as_deref(),
                widest.total()
            ),
            ("b", None, 65)
        );

        // A rewrite of one of b's own slots is counted once, as written.
        let widest = widest_snapshot_slots_after_write(
            &state,
            &slot_key("own-0"),
            mob_dsl::InstructionTargetKind::MemberAndForks,
            Some("b"),
        )
        .expect("member-targeted records name members");
        assert_eq!((widest.own, widest.from_forks, widest.total()), (64, 0, 65));

        // Active bytes: b's 640 of its own, the shared 7, and the 100 the
        // written record for a passes to forks.
        let widest = widest_snapshot_active_bytes_after_write(
            &state,
            &slot_key("family"),
            100,
            mob_dsl::InstructionTargetKind::MemberAndForks,
            Some("a"),
        )
        .expect("member-targeted records name members");
        assert_eq!(
            widest,
            WidestSnapshot {
                member: "b".to_string(),
                shared: 7,
                own: 640,
                forks_of: Some("a".to_string()),
                from_forks: 100,
            }
        );

        // Shared records only: no member is named.
        let mut shared_only = mob_dsl::MobMachineState::default();
        shared_only
            .operator_instruction_target_kind
            .insert(slot_key("tone"), mob_dsl::InstructionTargetKind::Mob);
        assert_eq!(
            widest_snapshot_slots_after_write(
                &shared_only,
                &slot_key("style"),
                mob_dsl::InstructionTargetKind::Profile,
                None,
            ),
            None
        );
    }
}
