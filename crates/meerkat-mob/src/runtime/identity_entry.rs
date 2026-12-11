//! Identity entries: the identities a host declared as its own durable
//! identities, as opposed to worker members, and the reads that show them
//! without waking anyone.
//!
//! MobMachine owns every fact here (`identity_entry_origins`). An entry's
//! member is a member like any other; the entry adds custody of the name:
//!
//! - no worker reconcile ([`super::MobHandle::reconcile`],
//!   [`super::MobHandle::ensure_member`]) spawns or retires an entry;
//! - no spawn without entry custody
//!   ([`super::SpawnMemberSpec::entry_custody`]) takes an entry's name: it is
//!   refused [`crate::MobError::IdentityMember`];
//! - the agent lane's member commands (retire, respawn, rotation, release,
//!   reload, cancellation, wiring) addressed to an entry are refused
//!   [`crate::MobError::IdentityMember`].
//!
//! An entry is recorded by the declared apply
//! ([`super::MobHandle::apply_declared_roster`]), by the membership commit of
//! a spawn, or by the dormant seat, whose spec carries entry custody, and by
//! the adoption of a legacy member
//! ([`super::MobHandle::adopt_legacy_identity_entry`]). Its member's journal
//! row records it ([`crate::event::MemberSpawnedEvent`]'s stored
//! `identity_entry`, or the adoption's binding row), so a restart restores a
//! seated entry without reading anything else. A rotation (a reset, a
//! deletion, a same-session successor) keeps it. An entry outlives a
//! retirement the declared apply did not start: it stays unseated
//! ([`EntryStanding::Unseated`]), and the next apply seats it again on its own
//! archived session. Only these end an entry: the end of an unlisted
//! retirement (a seated entry the declared apply's seal or one-entry unlist
//! marked); the one-entry unlist of an unseated entry, which a complete
//! roster's seal runs, on its own step, for each unseated entry it does not
//! list and no host's intent row names; the identity's removal
//! ([`super::MobHandle::remove_identity`], which tombstones its name: at once
//! for an unseated entry, at its member's retirement end for a seated one); a
//! host's adoption of the identity
//! ([`super::MobHandle::adopt_member_identity_declaration`]), which takes the
//! entry over (at once for an unseated entry, at the end of its member's
//! retirement with the cause [`MemberRetirementCause::HostAdopted`] for a
//! seated one) and ends the entry, not the identity; the mob's destroy and
//! the mob's reset.
//! An unseated roster-owned entry is not journaled: after a restart, the next
//! apply declares it again.
//!
//! An identity's end ends its live scoped tool grants, with those of the
//! session MobMachine holds for it then (its member's session, or its
//! entry's archived session record), before the step that ends it commits; a
//! failure fails that step. Ending grants for several identities in one step
//! is not atomic: the ends already made stay made (they fail closed), and a
//! retry ends the rest. MobMachine names the ends of the one-entry unlist and
//! the removal of an unseated entry, and of a respawn abandoned after its old
//! member's archive, whether its own step or a resume abandons it
//! (`IdentityEnded`). The retirement terminal
//! that ends an identity (a plain retire of a worker, or the end of an
//! unlisted or removed entry's retirement: `retirement_ends_identity`) and
//! the mob's reset, which ends every identity the mob held, read MobMachine's
//! state before their step. A destroy needs nothing: the next create mints a
//! new incarnation, whose identities hold none of the old grants. A host's
//! adoption ends no identity: the identity continues under the host's intent
//! and keeps its grants, so the takeover names no end, and the terminal of a
//! `HostAdopted` retirement keeps the identity.
//!
//! A created entry ([`IdentityEntryOrigin::Created`]) has its desired record
//! in the mob's identity store: its created entry row. Every start recovers
//! it from that row, after the journal replay and before the start's member
//! plan: a present row of a seated member records the member a created
//! entry; a present row whose member the journal shows retired (a build that
//! predates created entries retired it) records the entry owed its seat, and
//! the start seats it again, Dormant, on its archived session; a row pending
//! its host's preparation records it unseated
//! ([`UnseatedEntryCause::PreparationPending`]); and a removed entry's row
//! reserves its name for good ([`IdentityEntryRead::Removed`]). A row this
//! build cannot read, a row the journal contradicts, and a member row whose
//! origin this build does not know reserve the name as unreadable
//! ([`IdentityEntryRead::Unreadable`]). Nothing acts on a reserved name: no
//! spawn, seat, declaration, worker reconcile, adoption or agent-lane
//! command. The declared apply never declares over a created entry, and its
//! seal never unlists one.
//!
//! An entry's origin is its provenance, and with it the custody of its
//! desired record: the host's roster for a declared entry, the identity
//! store's created entry row for a created one. Custody decides only which
//! recovery reads that record at a start, which writer persists a change of
//! it, the name guards (the declared apply and entry custody never take a
//! created entry's name, and created custody never takes a declared entry's)
//! and the name reservations (tombstones and unreadable names). It decides
//! nothing about the entry's member: a created entry's member is a member
//! like any other, built from its profile, with its own labels, tools, grants
//! and wiring. A created entry may be placed or externally bound (hosted on
//! its first use) or held for its host's held protocol, as a declared one
//! may: its host's spawn holding its created custody creates it.
//!
//! The reads ([`super::MobHandle::identity_entry`],
//! [`super::MobHandle::identity_entries`], [`super::MobHandle::identity_census`],
//! [`super::MobHandle::identity_tombstones`],
//! [`super::MobHandle::member_lifecycle_events`],
//! [`super::MobHandle::members_holding_run_starts`],
//! [`super::MobHandle::identity_record`],
//! [`super::MobHandle::identity_record_census`]) need no actor command and
//! never wake a member. The first four read the machine state the actor last
//! published, as [`super::MobHandle::member_unmaterialized`] does; the answer
//! can be stale by the time the caller acts on it, and it never says whether a
//! member is materialized. The record reads read the identity store: a
//! store-owned identity's revision, spec, presence and provenance, and a
//! removed name's tombstone with its removal's record.

use std::ops::Bound;

use meerkat_core::types::SessionId;
use serde::{Deserialize, Serialize};

use crate::MobError;
use crate::event::{MemberRef, MobEvent, MobEventKind};
use crate::ids::{AgentIdentity, Generation, MobId, ProfileName};
use crate::machines::mob_machine as mob_dsl;

/// The most entries one [`super::MobHandle::identity_entries`] page and one
/// [`super::MobHandle::member_lifecycle_events`] page return.
pub const IDENTITY_ENTRY_PAGE_MAX: usize = 256;

/// The label key a legacy roster member names its own identity under. Read
/// once, by the legacy adoption's observation
/// ([`super::MobHandle::adopt_legacy_identity_entry`]), and nowhere else.
pub(crate) const LEGACY_IDENTITY_LABEL: &str = "agent_identity";

/// How an identity became an identity entry: its provenance, and with it the
/// custody of its desired record (see the module docs). Custody decides only
/// where that record lives, which recovery and writer use it, and the name
/// guards and reservations that follow; never the member's profile, labels,
/// grants or wiring. Its tools are its profile's too, except that a created
/// entry's row may hold tool overrides
/// ([`crate::identity::IdentityToolOverrides`]), which every build of its
/// member applies to the profile it resolved; no other custody holds them.
/// A created entry may be hosted on its first use or held for its host's
/// held protocol, as a declared one may.
///
/// The handle's entry reads and the journal's rows answer with this type.
/// MobMachine's own state holds the generated machine enum of the same name
/// and variants (`machines::mob_machine::IdentityEntryOrigin`); this type is
/// its public projection, which a new machine variant extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum IdentityEntryOrigin {
    /// The host declared it: a spawn or a dormant seat whose spec carried
    /// entry custody, or the adoption of a legacy member. Its desired record
    /// is the host's roster.
    Declared,
    /// Created at runtime: its desired record is its created entry row in
    /// the mob's identity store, from which every start recovers it. No
    /// declared apply declares over it or unlists it.
    Created,
}

impl IdentityEntryOrigin {
    pub(crate) fn from_machine(origin: mob_dsl::IdentityEntryOrigin) -> Self {
        match origin {
            mob_dsl::IdentityEntryOrigin::Declared => Self::Declared,
            mob_dsl::IdentityEntryOrigin::Created => Self::Created,
        }
    }

    pub(crate) fn to_machine(self) -> mob_dsl::IdentityEntryOrigin {
        match self {
            Self::Declared => mob_dsl::IdentityEntryOrigin::Declared,
            Self::Created => mob_dsl::IdentityEntryOrigin::Created,
        }
    }

    /// The stored token of the origin in a journal row.
    pub(crate) fn as_stored(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Created => "created",
        }
    }

    /// The origin a journal row's stored token names. `None` for a token
    /// this build does not know (a row a later release wrote): the row keeps
    /// the token as stored, and its replay reserves the identity's name as
    /// unreadable, so nothing acts on it.
    pub(crate) fn from_stored(token: &str) -> Option<Self> {
        match token {
            "declared" => Some(Self::Declared),
            "created" => Some(Self::Created),
            _ => None,
        }
    }
}

/// Why an identity entry has no member ([`EntryStanding::Unseated`]).
///
/// MobMachine's own state holds the generated machine enum of the same name
/// and variants (`machines::mob_machine::UnseatedEntryCause`); this type is
/// its public projection, which a new machine variant extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UnseatedEntryCause {
    /// The declared apply owes the entry a seat: an apply seats it Dormant, on
    /// its archived session when the identity has one.
    SeatOwed,
    /// A placed or externally bound entry: its host creates the member when
    /// the identity is first used (a spawn whose spec carries entry custody).
    HostedOnFirstUse,
    /// The host declared the entry's creation held, and the identity was never
    /// created: the host's held protocol creates it
    /// ([`super::MobHandle::spawn_held_until`] with entry custody), never a
    /// dormant seat.
    HeldCreation,
    /// An entry of either custody, never seated, awaiting its host's
    /// preparation before its first seat: it has no member until its host
    /// settles the preparation (a store-owned identity's settle, a
    /// roster-owned one's next declaration, or the activation of its held
    /// construction), and no other seat takes its name meanwhile.
    PreparationPending,
    /// An archived store-owned identity
    /// ([`super::MobHandle::archive_identity`]): it has no member until its
    /// unarchive, which seats it again on its archived session, and keeps
    /// its name and its record.
    Archived,
}

impl UnseatedEntryCause {
    pub(crate) fn from_machine(cause: mob_dsl::UnseatedEntryCause) -> Self {
        match cause {
            mob_dsl::UnseatedEntryCause::SeatOwed => Self::SeatOwed,
            mob_dsl::UnseatedEntryCause::HostedOnFirstUse => Self::HostedOnFirstUse,
            mob_dsl::UnseatedEntryCause::HeldCreation => Self::HeldCreation,
            mob_dsl::UnseatedEntryCause::PreparationPending => Self::PreparationPending,
            mob_dsl::UnseatedEntryCause::Archived => Self::Archived,
        }
    }
}

/// Why an identity's host preparation is owed
/// ([`IdentityEntryView::host_preparation`]). While one is owed, every wake
/// of the identity's member (a host's, a peer's, the boot plan's) is refused
/// with [`crate::MemberWakeRefusal::HostPreparationPending`], retryable.
///
/// MobMachine's own state holds the generated machine enum of the same name
/// and variants (`machines::mob_machine::HostPreparationCause`); this type is
/// its public projection, which a new machine variant extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostPreparationCause {
    /// A first-boot request the host named when it built the mob
    /// ([`super::MobBuilder::with_host_pending_members`]) and has not carried
    /// out: a seat on the request's session, a rotation, or the declared
    /// apply's carry-out of the request.
    FirstBootRow,
    /// The host's roster moved the member to another role without declaring
    /// the migration: the member is held until an apply declares the move or
    /// restores the role.
    RoleMigrationUndeclared,
    /// A build preparation the host asked to retry.
    BuildPreparationRetry,
}

impl HostPreparationCause {
    pub(crate) fn from_machine(cause: mob_dsl::HostPreparationCause) -> Self {
        match cause {
            mob_dsl::HostPreparationCause::FirstBootRow => Self::FirstBootRow,
            mob_dsl::HostPreparationCause::RoleMigrationUndeclared => Self::RoleMigrationUndeclared,
            mob_dsl::HostPreparationCause::BuildPreparationRetry => Self::BuildPreparationRetry,
        }
    }
}

/// Why the last wake of an identity's member ended retryable
/// ([`IdentityEntryView::wake_retrying`]): the wake left the member Dormant,
/// not Broken, and a later wake takes it up again.
///
/// MobMachine's own state holds the generated machine enum of the same name
/// and variants (`machines::mob_machine::MemberWakeRetryableKind`); this type
/// is its public projection, which a new machine variant extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemberWakeRetryableKind {
    /// The member's session could not be restored or created for now: its
    /// store, its runtime authority, its hosting claim or its provider
    /// credential could not be had, work was still in flight on the session,
    /// or the session service had no place under its limit.
    ResumeGateUnavailable,
    /// Another holder has the member's hosting claim. No wake ends so today:
    /// the mob machine's vocabulary holds the kind and no step of the mob
    /// sends it.
    HostingClaimHeld,
    /// The wake, or the readiness step of a member held for its readiness,
    /// outlasted its bound.
    WakeTimedOut,
    /// The host's build preparer asked to retry the member's build
    /// preparation.
    BuildPreparationRefused,
}

impl MemberWakeRetryableKind {
    pub(crate) fn from_machine(kind: mob_dsl::MemberWakeRetryableKind) -> Self {
        match kind {
            mob_dsl::MemberWakeRetryableKind::ResumeGateUnavailable => Self::ResumeGateUnavailable,
            mob_dsl::MemberWakeRetryableKind::HostingClaimHeld => Self::HostingClaimHeld,
            mob_dsl::MemberWakeRetryableKind::WakeTimedOut => Self::WakeTimedOut,
            mob_dsl::MemberWakeRetryableKind::BuildPreparationRefused => {
                Self::BuildPreparationRefused
            }
        }
    }
}

/// Why a member's retirement started, when its journal row records it
/// ([`MemberLifecycleEvent::RetirementStarted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemberRetirementCause {
    /// The declared apply's seal, or the one-entry unlist, unlisted the
    /// member's identity entry: the end of the retirement ends the entry.
    Unlisted,
    /// The identity was removed ([`super::MobHandle::remove_identity`]):
    /// the end of the retirement ends the entry and tombstones its name.
    Removed,
    /// The store-owned identity was archived
    /// ([`super::MobHandle::archive_identity`]): the end of the retirement
    /// leaves the entry unseated, archived, on its archived session.
    Archived,
    /// A host's identity intent adopted the identity
    /// ([`super::MobHandle::adopt_member_identity_declaration`]) and took its
    /// declared entry over: the end of the retirement ends the entry, and
    /// the identity reconciler materializes the member again under the
    /// host's intent, as no entry. The adoption ends the identity's entry,
    /// not the identity: the identity continues under the host's intent and
    /// keeps its scoped tool grants.
    HostAdopted,
}

impl MemberRetirementCause {
    /// The stored token of the cause in a retirement start row.
    pub(crate) fn as_stored(self) -> &'static str {
        match self {
            Self::Unlisted => "unlisted",
            Self::Removed => "removed",
            Self::Archived => "archived",
            Self::HostAdopted => "host_adopted",
        }
    }

    /// The cause a retirement start row's stored token names. `None` for a
    /// token this build does not know (a row a later release wrote): the
    /// retirement then replays as one the seal did not start, which keeps the
    /// entry unseated, and the next apply seals the roster again.
    pub(crate) fn from_stored(token: &str) -> Option<Self> {
        match token {
            "unlisted" => Some(Self::Unlisted),
            "removed" => Some(Self::Removed),
            "archived" => Some(Self::Archived),
            "host_adopted" => Some(Self::HostAdopted),
            _ => None,
        }
    }
}

/// The notice that an identity was seated on a fresh session because the
/// archived session it was last bound to is gone from the store: its history
/// is not available to the new session. The declared apply answers it
/// ([`super::DeclaredEntryOutcome::Seated`]) and the seat's journal row
/// records it ([`MemberLifecycleEvent::Spawned`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HistoryUnavailable {
    /// The archived session the identity's member was last bound to.
    pub previous_session: SessionId,
}

impl HistoryUnavailable {
    pub(crate) fn new(previous_session: SessionId) -> Self {
        Self { previous_session }
    }
}

/// The answer of [`super::MobHandle::adopt_legacy_identity_entry`]: the
/// machine's verdict for one legacy member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LegacyIdentityEntryAdoption {
    /// The member is now an identity entry; the adoption is journaled.
    Adopted,
    /// The identity is an entry already: nothing changed, and its spawn row
    /// was not read.
    AlreadyAnEntry,
    /// A worker holds the name: the member's spawn row carries neither the
    /// durable-identity continuity marker nor the legacy identity label
    /// naming its own id.
    NameHeldByWorker,
    /// The member is placed on a member host, bound to no session, or
    /// retiring: it is not adopted.
    NotAdoptable,
    /// No member holds the identity.
    NotSeated,
    /// This composition of the mob is not authoritative: it adopts nothing.
    NonAuthoritative,
}

/// A seated member's facts, as MobMachine records them. Never says whether
/// the member is materialized in this process.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SeatedMember {
    /// The incarnation's generation.
    pub generation: Generation,
    /// The session the member is bound to; `None` for a member bound to no
    /// session (a peer-only member, or one whose retirement released it).
    pub session_id: Option<SessionId>,
    /// The profile the incarnation runs.
    pub profile: ProfileName,
    /// The incarnation's runtime mode.
    pub runtime_mode: crate::MobRuntimeMode,
    /// Whether the incarnation's runtime admits external work by its
    /// profile (or its host's override at spawn). For an identity entry it
    /// is the rule the entry's host applies to the external work it delivers
    /// on the entry's behalf: MobMachine admits no external work to an entry
    /// itself.
    pub externally_addressable: bool,
}

/// Where an identity's member stands.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryStanding {
    /// A member holds the identity.
    Seated(SeatedMember),
    /// The member's retirement started and has not finished.
    Retiring(SeatedMember),
    /// No member holds the identity entry, for a typed cause. A worker is
    /// never unseated: a name no member holds is no worker.
    Unseated(UnseatedEntryCause),
}

/// A member MobMachine records Broken: its restore failed, and the failure's
/// stable code when the refusal named one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberBrokenFact {
    /// The failure's display reason.
    pub reason: String,
    /// The stable refusal code, when the failure came from a host refusal.
    pub code: Option<String>,
}

/// An identity entry, as MobMachine records it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityEntryView {
    /// The entry's identity.
    pub identity: AgentIdentity,
    /// How the identity became an entry.
    pub origin: IdentityEntryOrigin,
    /// Where its member stands.
    pub standing: EntryStanding,
    /// Set when the member is Broken.
    pub broken: Option<MemberBrokenFact>,
    /// The host preparation the identity owes, with its cause: while one is
    /// owed, its member's wakes are refused, retryable.
    pub host_preparation: Option<HostPreparationCause>,
    /// The target of the identity's rotation in flight, if one is: a new
    /// session (a reset, a deletion), or the member's own session (a
    /// same-session successor).
    pub rotation_in_flight: Option<super::RotationTarget>,
    /// The session the identity's member was bound to when its retirement
    /// archived it, while no member holds the identity: an archived
    /// identity's unarchive, and a declared entry's next seat, revive it on
    /// that session.
    pub archived_session: Option<SessionId>,
    /// Why the last wake of the identity's member ended retryable, while
    /// the member has not become live, been recorded Broken or ended its
    /// seat since: the member is Dormant, or being woken again, and it
    /// serves nothing until a wake of it ends live. The mob takes the wake
    /// up again itself: its retry timer wakes a member that owes boot work,
    /// and a delivery wakes any other. `None` once a wake ends live, and for
    /// a member whose wakes never ended retryable. Kept in this process
    /// only: a mob built again starts with none.
    pub wake_retrying: Option<MemberWakeRetryableKind>,
}

/// A worker member: a member whose identity is not an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkerMember {
    /// Where the member stands.
    pub standing: EntryStanding,
    /// Set when the member is Broken.
    pub broken: Option<MemberBrokenFact>,
}

/// The answer of [`super::MobHandle::identity_entry`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityEntryRead {
    /// The identity is no entry: a worker member holds it, or nothing does.
    NotAnEntry { worker: Option<WorkerMember> },
    /// The identity is an entry.
    Entry(IdentityEntryView),
    /// The identity's entry is one this build cannot read: its created entry
    /// row is in a format this build does not know, the journal contradicts
    /// the row, or its member's row names an origin this build does not
    /// know. The name is reserved: it keeps what the journal recorded for
    /// it, and nothing new acts on it (no spawn or seat starts, and no
    /// declaration, worker reconcile, adoption or agent-lane command acts).
    /// `member` is where the member that holds the name stands, if one does.
    Unreadable { member: Option<EntryStanding> },
    /// The identity was removed, whatever its custody: its name is never an
    /// entry or a member again.
    Removed,
}

/// One page of [`super::MobHandle::identity_entries`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityEntryPage {
    /// The entries after the page's start, in identity order.
    pub entries: Vec<IdentityEntryView>,
    /// The names of the page whose entry this build cannot read
    /// ([`IdentityEntryRead::Unreadable`]), in identity order: listed here,
    /// never in `entries`. Each counts toward the page's limit.
    pub unreadable: Vec<AgentIdentity>,
    /// The identity to start the next page after; `None` on the last page.
    pub next: Option<AgentIdentity>,
}

/// The unseated entries of an [`IdentityCensus`], by cause.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnseatedEntryCounts {
    /// Entries owed a seat ([`UnseatedEntryCause::SeatOwed`]).
    pub seat_owed: usize,
    /// Entries hosted on their first use
    /// ([`UnseatedEntryCause::HostedOnFirstUse`]).
    pub hosted_on_first_use: usize,
    /// Entries awaiting their held creation
    /// ([`UnseatedEntryCause::HeldCreation`]).
    pub held_creation: usize,
    /// Entries of either custody awaiting their host's preparation before
    /// their first seat ([`UnseatedEntryCause::PreparationPending`]). Their
    /// deliveries are refused `host_preparation_pending`, as those of an
    /// entry whose host preparation is owed
    /// ([`IdentityCensus::host_preparations_owed`]): the two are disjoint.
    pub preparation_pending: usize,
    /// Archived store-owned identities ([`UnseatedEntryCause::Archived`]).
    pub archived: usize,
}

/// One page of [`super::MobHandle::identity_tombstones`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityTombstonePage {
    /// The removed names after the page's start, of either custody, in
    /// identity order: each is never an identity or a member again. Its
    /// removal's record (who removed it, when, under which consent) is its
    /// row's ([`super::MobHandle::identity_record`]).
    pub removed: Vec<AgentIdentity>,
    /// The name to start the next page after; `None` on the last page.
    pub next: Option<AgentIdentity>,
}

/// The counts of [`super::MobHandle::identity_record_census`]: the mob's
/// records in its identity store (its v2 rows) and what a downgrade cycle
/// settles before it runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityRecordCensus {
    /// Every v2 row of the mob: store-owned identities present, pending
    /// their host's preparation or archived, removed names of either
    /// custody (tombstones), and rows this build cannot read. A removal
    /// writes its name's tombstone and an archive keeps its row, so only the
    /// downgrade cycle's purge deletes them
    /// ([`super::MobHandle::purge_created_identities`]): a mob that holds
    /// any has no supported downgrade to a release before 0.9.9 but through
    /// that cycle.
    pub created_rows: usize,
    /// Rows of archived store-owned identities.
    pub archived: usize,
    /// Tombstones: the rows of removed names, of either custody.
    pub tombstones: usize,
    /// Rows this build cannot read.
    pub unreadable: usize,
    /// Identities of either custody awaiting their host's preparation before
    /// their first seat: a host with retained issuance settles or removes
    /// them before a downgrade.
    pub preparations_open: usize,
    /// Held construction attempts open, held or activating.
    pub constructions_held: usize,
    /// Seated store-owned identities whose member's last seat row predates
    /// their row's labels or profile: the seat row keeps its labels until
    /// the member is seated again, restamped or respawned with the row's
    /// labels (Apply now, [`super::MemberRespawn::with_labels`]), and its
    /// role until its restamp. A seat whose row records its owed label
    /// restamp ([`Self::label_restamps_owed`]) carries the row's labels at
    /// its builds meanwhile, and reads them on the mob's roster from the
    /// update's commit and from each start on (a host's own respawn of the
    /// member with other labels in between keeps those on its roster entry
    /// until the next start or the restamp); any other stale seat keeps
    /// its seat's labels there. A downgrade rebuilds such a member from its
    /// seat row.
    pub seats_stale: usize,
    /// Rows that record their seat is owed a label restamp
    /// (`CreatedIdentityRecord::label_restamp_owed`): an update committed
    /// while the member's seat row carried other labels, and no seat row
    /// has carried the row's labels since. No update of the identity's
    /// labels and no retry of one seats its member. A respawn with
    /// the row's labels ([`super::MobHandle::respawn`] or
    /// [`super::MobHandle::respawn_member`]), or a runtime-mode or role
    /// restamp, settles
    /// it; a member no same-session successor can serve is settled by a
    /// rotation ([`super::MobHandle::rotate_member`]), and an archive or a
    /// removal drops the record. The row lets the record go when one of
    /// these acts observes the seat: a seat row another act wrote keeps
    /// it counted until then. A release before 0.9.15 reads such a
    /// row as unreadable, for its identity alone: settle them before a
    /// rollback.
    pub label_restamps_owed: usize,
}

/// The row counts of [`IdentityRecordCensus`]: one mob's rows of schema
/// version 2 and later in its identity store, counted with no running mob,
/// of a store file ([`crate::MobStorage::read_identity_record_rows`]) or of a
/// storage ([`crate::MobStorage::identity_record_rows`]), by the rule
/// [`super::MobHandle::identity_record_census`] counts a running mob's rows
/// by. It carries the row counts only (the owed label restamps are a fact of
/// the rows): the census's other counts
/// (`preparations_open`, `constructions_held`, `seats_stale`) read a running
/// mob's machine state and journal, which a store read does not, so they are
/// not reported as zeros nothing read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityRecordRows {
    /// Every row of schema version 2 and later: store-owned identities
    /// present, pending their host's preparation or archived, removed names
    /// of either custody (tombstones), and rows this build cannot read. A mob
    /// that holds any has no supported downgrade to a release before 0.9.9
    /// (see [`IdentityRecordCensus::created_rows`]).
    pub created_rows: usize,
    /// Rows of archived store-owned identities.
    pub archived: usize,
    /// Tombstones: the rows of removed names, of either custody.
    pub tombstones: usize,
    /// Rows this build cannot read.
    pub unreadable: usize,
    /// Rows that record their seat is owed a label restamp
    /// (see [`IdentityRecordCensus::label_restamps_owed`]): a release before
    /// 0.9.15 reads such a row as unreadable, for its identity alone, so
    /// they are settled before a rollback. A row this build cannot read is
    /// counted in `unreadable` only.
    pub label_restamps_owed: usize,
}

impl IdentityRecordRows {
    /// Count one row of the created identity scan, as the census counts it:
    /// every row counts in `created_rows`; a removed name's row is also a
    /// tombstone, an archived identity's row also archived, a row that
    /// records an owed label restamp also among those, and a row this build
    /// cannot read also unreadable.
    pub(crate) fn count_row(&mut self, observation: &crate::identity::CreatedIdentityObservation) {
        self.created_rows += 1;
        match observation {
            crate::identity::CreatedIdentityObservation::Created(record) => {
                match &record.presence {
                    crate::identity::CreatedIdentityPresence::Removed => self.tombstones += 1,
                    crate::identity::CreatedIdentityPresence::Archived { .. } => self.archived += 1,
                    crate::identity::CreatedIdentityPresence::Present
                    | crate::identity::CreatedIdentityPresence::PendingPreparation { .. } => {}
                }
                if record.label_restamp_owed {
                    self.label_restamps_owed += 1;
                }
            }
            crate::identity::CreatedIdentityObservation::Unreadable { .. } => {
                self.unreadable += 1;
            }
        }
    }

    /// Count every row of `mob_id`'s created identity scan through `store`,
    /// page by page, showing each row to `visit` as it is counted. A store
    /// read that fails fails the count: a row the store may hold is never
    /// counted as absent.
    pub(crate) async fn scan(
        store: &dyn crate::store::MobIdentityMemberStore,
        mob_id: &MobId,
        mut visit: impl FnMut(&AgentIdentity, &crate::identity::CreatedIdentityObservation),
    ) -> Result<Self, crate::store::MobStoreError> {
        let mut rows = Self::default();
        let mut after = None;
        loop {
            let page = store
                .scan_created_identity_rows(
                    mob_id,
                    after.as_ref(),
                    crate::store::IDENTITY_INTENT_SCAN_PAGE_MAX,
                )
                .await?;
            for (identity, observation) in &page.observations {
                rows.count_row(observation);
                visit(identity, observation);
            }
            match page.next {
                None => return Ok(rows),
                Some(next) if after.as_ref().is_none_or(|current| &next > current) => {
                    after = Some(next);
                }
                Some(_) => {
                    return Err(crate::store::MobStoreError::Internal(format!(
                        "the created identity scan of mob '{mob_id}' returned a non-advancing \
                         cursor"
                    )));
                }
            }
        }
    }
}

impl std::ops::AddAssign for IdentityRecordRows {
    fn add_assign(&mut self, other: Self) {
        self.created_rows += other.created_rows;
        self.archived += other.archived;
        self.tombstones += other.tombstones;
        self.unreadable += other.unreadable;
        self.label_restamps_owed += other.label_restamps_owed;
    }
}

impl std::iter::Sum for IdentityRecordRows {
    fn sum<I: Iterator<Item = Self>>(rows: I) -> Self {
        rows.fold(Self::default(), |mut total, rows| {
            total += rows;
            total
        })
    }
}

/// The ordinary identity row counts and the saved tool choices observed in
/// the same store snapshot. A row can hold several choices but counts once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityStoreRowCensus {
    /// Counts under the same rule as the running mob's identity census.
    pub rows: IdentityRecordRows,
    /// Readable rows with nonempty tool overrides, including archived rows.
    /// For `rows.unreadable` other rows the presence of a choice is unknown.
    pub tool_choices: usize,
}

impl std::ops::AddAssign for IdentityStoreRowCensus {
    fn add_assign(&mut self, other: Self) {
        self.rows += other.rows;
        self.tool_choices += other.tool_choices;
    }
}

impl std::iter::Sum for IdentityStoreRowCensus {
    fn sum<I: Iterator<Item = Self>>(counts: I) -> Self {
        counts.fold(Self::default(), |mut total, counts| {
            total += counts;
            total
        })
    }
}

/// Why [`crate::MobStorage::read_identity_record_rows`] or
/// [`crate::MobStorage::identity_record_rows`] refused or failed to count a
/// mob store's identity-store rows. The readers never create, migrate or
/// otherwise write a store, whatever the outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IdentityRecordRowsReadError {
    /// No store exists at the path.
    #[error("no mob store exists at {}", path.display())]
    StoreMissing { path: std::path::PathBuf },
    /// The file is not a mob store this build reads: it carries no mob
    /// schema, a schema from a newer build, or a schema this build does not
    /// recognize.
    #[error("{} is not a mob store this build reads: {detail}", path.display())]
    ForeignSchema {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The store could not be read.
    #[error("mob store read failed: {0}")]
    Read(#[from] crate::store::MobStoreError),
}

/// The counts of [`super::MobHandle::identity_census`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct IdentityCensus {
    /// Identity entries the host declared.
    pub declared: usize,
    /// Identity entries created at runtime
    /// ([`IdentityEntryOrigin::Created`]).
    pub created: usize,
    /// Entries whose member is seated and not retiring.
    pub seated: usize,
    /// Entries whose member's retirement is in flight.
    pub retiring: usize,
    /// Entries no member holds, by cause.
    pub unseated_by_cause: UnseatedEntryCounts,
    /// Entries whose member is Broken.
    pub broken: usize,
    /// Entries whose member's host preparation is owed, whatever its cause
    /// ([`IdentityEntryView::host_preparation`]: a first-boot request, an
    /// undeclared role move, a build preparation to retry). Disjoint from
    /// the entries awaiting their host's preparation before their first
    /// seat ([`UnseatedEntryCounts::preparation_pending`]).
    pub host_preparations_owed: usize,
    /// Entries with a rotation in flight.
    pub rotation_in_flight: usize,
    /// Names of removed identities, of either custody
    /// ([`IdentityEntryRead::Removed`]).
    pub tombstoned: usize,
    /// Names whose entry this build cannot read
    /// ([`IdentityEntryRead::Unreadable`]). They are counted here alone,
    /// and while there is one the census is incomplete
    /// ([`Self::is_complete`]).
    pub unreadable: usize,
}

impl IdentityCensus {
    /// Whether the census counts every identity entry of the mob: `false`
    /// while a name's entry is unreadable ([`Self::unreadable`]), since the
    /// other counts cannot include what this build cannot read.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.unreadable == 0
    }
}

/// A position in a mob's journal: the cursor of the last event a reader
/// consumed. [`Self::START`] is before the first event.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MobJournalCursor(u64);

impl MobJournalCursor {
    /// Before the first event.
    pub const START: Self = Self(0);

    /// The cursor of a journal event.
    #[must_use]
    pub const fn new(cursor: u64) -> Self {
        Self(cursor)
    }

    /// The raw cursor.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// What seated a member incarnation, when a rotation did: the `rotation` of
/// [`MemberLifecycleEvent::Spawned`].
///
/// Each fact is MobMachine's: a rotation's terminal step, the generation the
/// machine retained for an identity no member held, or the respawn hold a
/// retirement left for its successor. The seat's journal row records it, so
/// a reader pairs a retirement with the seat that follows it from the facts
/// alone, never from their positions in the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SeatRotation {
    /// A rotation's terminal step seated the incarnation: the same MobMachine
    /// step retired the identity's incarnation `predecessor`, whose `Retired`
    /// fact names this rotation ([`RetiredRotation`]), and seated this one
    /// at `target`, a new session (a reset, a deletion) or the member's own
    /// (a same-session successor).
    #[non_exhaustive]
    Successor {
        /// The incarnation the same step retired.
        predecessor: Generation,
        /// Where the rotation seated this incarnation.
        target: super::RotationTarget,
    },
    /// A fresh life of an identity no member held
    /// ([`super::MobHandle::rotate_member`] of an identity whose last
    /// incarnation's retirement had ended): it follows `predecessor`, that
    /// last incarnation, the generation MobMachine retained for the identity
    /// since the mob's last reset. The rotation is the request's; the seat is
    /// an ordinary one, and nothing retired in its step.
    #[non_exhaustive]
    FreshLifeAfter {
        /// The identity's last incarnation, which its own retirement ended.
        predecessor: Generation,
    },
    /// A respawn seated the incarnation in two machine steps
    /// ([`super::MobHandle::respawn`] or
    /// [`super::MobHandle::respawn_with_successor_spec`] of a member no
    /// identity entry holds, or the replacement an identity reconcile seats
    /// for the member it retired): the retirement of `predecessor` held the
    /// identity's topology for its successor (MobMachine's respawn hold),
    /// and this seat's step took the hold. The retirement, a step of its
    /// own, names no rotation.
    #[non_exhaustive]
    RespawnAfter {
        /// The incarnation the respawn retired.
        predecessor: Generation,
    },
}

impl SeatRotation {
    /// A rotation's terminal step that retired `predecessor` and seated the
    /// incarnation at `target`.
    #[must_use]
    pub fn successor(predecessor: Generation, target: super::RotationTarget) -> Self {
        Self::Successor {
            predecessor,
            target,
        }
    }

    /// A fresh life of an identity no member held, following its last
    /// incarnation `predecessor`.
    #[must_use]
    pub fn fresh_life_after(predecessor: Generation) -> Self {
        Self::FreshLifeAfter { predecessor }
    }

    /// A respawn's seat, following the incarnation `predecessor` the
    /// respawn retired.
    #[must_use]
    pub fn respawn_after(predecessor: Generation) -> Self {
        Self::RespawnAfter { predecessor }
    }

    /// The incarnation the seated one follows.
    #[must_use]
    pub fn predecessor(&self) -> Generation {
        match self {
            Self::Successor { predecessor, .. }
            | Self::FreshLifeAfter { predecessor }
            | Self::RespawnAfter { predecessor } => *predecessor,
        }
    }

    /// The stored form of the seat rotation on a seat's journal row
    /// (`seat_rotation`): its kind, the incarnation it follows and, for a
    /// rotation's terminal step, its target in the target's own serde form.
    pub(crate) fn to_stored(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(match self {
            Self::Successor {
                predecessor,
                target,
            } => StoredSeatRotation {
                kind: "successor",
                predecessor: *predecessor,
                target: Some(*target),
            },
            Self::FreshLifeAfter { predecessor } => StoredSeatRotation {
                kind: "fresh_life_after",
                predecessor: *predecessor,
                target: None,
            },
            Self::RespawnAfter { predecessor } => StoredSeatRotation {
                kind: "respawn_after",
                predecessor: *predecessor,
                target: None,
            },
        })
    }

    /// The seat rotation a stored form names, read kind first. A form this
    /// build cannot read (a kind, a target or a shape a later release
    /// wrote) reads as none, so its row decodes as an ordinary seat: the
    /// rotation is journal-only, and the replay reads none of it.
    pub(crate) fn from_stored(value: &serde_json::Value) -> Option<Self> {
        let kind = value.get("kind")?.as_str()?;
        let predecessor = || stored_field::<Generation>(value, "predecessor");
        match kind {
            "successor" => Some(Self::successor(
                predecessor()?,
                stored_field(value, "target")?,
            )),
            "fresh_life_after" => Some(Self::fresh_life_after(predecessor()?)),
            "respawn_after" => Some(Self::respawn_after(predecessor()?)),
            _ => None,
        }
    }
}

/// The stored form of a [`SeatRotation`]: its kind, the incarnation it
/// follows and, for a rotation's terminal step, its target, under the
/// target's own serde form (the token a retirement start's rotation record
/// stores too, and the one map from a target to its token).
#[derive(Serialize)]
struct StoredSeatRotation {
    kind: &'static str,
    predecessor: Generation,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<super::RotationTarget>,
}

/// The stored form of a [`RetiredRotation`], its target under the target's
/// own serde form.
#[derive(Serialize)]
struct StoredRetiredRotation<'a> {
    target: super::RotationTarget,
    successor: Generation,
    successor_role: &'a ProfileName,
}

/// The field `key` of a journal-only fact's stored form, read as `T`: none
/// when the field is absent or in a form this build cannot read.
fn stored_field<T: serde::de::DeserializeOwned>(value: &serde_json::Value, key: &str) -> Option<T> {
    value
        .get(key)
        .cloned()
        .and_then(|field| serde_json::from_value(field).ok())
}

/// The rotation whose terminal step retired a member incarnation: the
/// `rotation` of [`MemberLifecycleEvent::Retired`]. The same MobMachine step
/// seated the identity's next incarnation, `successor`, under
/// `successor_role`, and its `Spawned` fact names this retirement back
/// ([`SeatRotation::Successor`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RetiredRotation {
    /// Where the rotation seated the next incarnation: a new session (a
    /// reset, a deletion) or the member's own (a same-session successor).
    pub target: super::RotationTarget,
    /// The incarnation the same step seated.
    pub successor: Generation,
    /// The role the same step seated it under.
    pub successor_role: ProfileName,
}

impl RetiredRotation {
    /// The rotation that seated `successor` under `successor_role` at
    /// `target`.
    #[must_use]
    pub fn new(
        target: super::RotationTarget,
        successor: Generation,
        successor_role: ProfileName,
    ) -> Self {
        Self {
            target,
            successor,
            successor_role,
        }
    }

    /// The stored form of the rotation on a retirement's journal row
    /// (`retired_rotation`).
    pub(crate) fn to_stored(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(StoredRetiredRotation {
            target: self.target,
            successor: self.successor,
            successor_role: &self.successor_role,
        })
    }

    /// The rotation a stored form names. A form this build cannot read (a
    /// target or a shape a later release wrote) reads as none, so its row
    /// decodes with its other facts: the rotation is journal-only, and the
    /// replay reads none of it.
    pub(crate) fn from_stored(value: &serde_json::Value) -> Option<Self> {
        Some(Self::new(
            stored_field(value, "target")?,
            stored_field(value, "successor")?,
            stored_field(value, "successor_role")?,
        ))
    }
}

/// One member lifecycle fact of the journal.
///
/// Every fact is one MobMachine decided, read from the journal row that
/// records it: a row records the machine's state before the step that wrote
/// it, or the step's own journal effect. A retirement's facts, a seat's
/// rotation and a placed seat's session read as absent on a row written
/// before they were recorded (a seat's own session binding is one every seat
/// row records), or in a form this build cannot read. Two rows that close a
/// spawn record no retirement facts: the row after a membership step that
/// failed once the spawn row was durable, and the end of a resumed spawn's
/// rollback, which MobMachine records without a journal effect. No row
/// records the runtime registration an incarnation held: a registration
/// belongs to one process, and none of a stopped process outlives it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemberLifecycleEvent {
    /// A member incarnation was seated: spawned, seated dormant, or seated by
    /// a rotation's terminal. `identity_entry` is set for the member of an
    /// identity entry, and `history_unavailable` for an identity seated on a
    /// fresh session because its archived session is gone from the store.
    /// `session_id` is the session it was seated on (a placed member's, the
    /// session its member host keeps; none for a member bound to no session
    /// of its own, a peer-only member), and `rotation` is set when a rotation
    /// or a respawn seated it ([`SeatRotation`]).
    #[non_exhaustive]
    Spawned {
        agent_identity: AgentIdentity,
        generation: Generation,
        role: ProfileName,
        identity_entry: Option<IdentityEntryOrigin>,
        history_unavailable: Option<HistoryUnavailable>,
        session_id: Option<SessionId>,
        rotation: Option<SeatRotation>,
    },
    /// A legacy member was adopted as an identity entry.
    #[non_exhaustive]
    EntryAdopted {
        agent_identity: AgentIdentity,
        generation: Generation,
        origin: IdentityEntryOrigin,
    },
    /// A member's retirement started. `rotation` is set when the retirement
    /// carries out a rotation, with its target: its terminal seats the
    /// identity's next incarnation in the same step (a `Retired` and a
    /// `Spawned` fact). `cause` is set when the journal records why the
    /// retirement started: the declared apply unlisted the identity
    /// ([`MemberRetirementCause::Unlisted`]), and the retirement's end ends
    /// its entry.
    #[non_exhaustive]
    RetirementStarted {
        agent_identity: AgentIdentity,
        generation: Generation,
        rotation: Option<super::RotationTarget>,
        cause: Option<MemberRetirementCause>,
    },
    /// A member incarnation was retired. `session_id` is the session it was
    /// bound to at its end (none for a peer-only member). `identity_entry`
    /// is the identity entry it was the member of when its retirement ended,
    /// set even when that end ended the entry. `cause` says why the
    /// incarnation ended: [`MemberRetirementCause::Unlisted`] when the
    /// declared apply's seal unlisted the identity and the end ended its
    /// entry; none for any other end. `rotation` is set when a rotation's
    /// terminal step retired it and seated the identity's next incarnation
    /// in the same step ([`RetiredRotation`]); such an end has no cause.
    /// `jobs_not_ended` names, by job id, the background shell jobs of that
    /// session that had not ended when the retirement recorded its row: jobs
    /// the session's archive asked to end whose end was not yet recorded,
    /// and jobs it did not reach. A job named here may have ended since (its
    /// own read says). It is `Some` when the retirement's read of the
    /// archived session answered, and an empty list is then that read's
    /// word that none was left; it is `None` when nothing is known: the
    /// retirement archived no session, the session service could not say or
    /// refused the read, or the row was written by an earlier release.
    /// `None` is never "no job was left".
    #[non_exhaustive]
    Retired {
        agent_identity: AgentIdentity,
        generation: Generation,
        role: ProfileName,
        session_id: Option<SessionId>,
        identity_entry: Option<IdentityEntryOrigin>,
        cause: Option<MemberRetirementCause>,
        rotation: Option<RetiredRotation>,
        jobs_not_ended: Option<Vec<String>>,
    },
    /// A legacy member reset carried the member to its next generation.
    #[non_exhaustive]
    Reset {
        agent_identity: AgentIdentity,
        previous_generation: Generation,
        new_generation: Generation,
    },
    /// The mob was reset: no member before it is a member after it.
    #[non_exhaustive]
    MobReset,
}

/// One journal event of [`MemberLifecyclePage`], at its cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberLifecycleRecord {
    /// The event's journal cursor.
    pub cursor: MobJournalCursor,
    /// When the event was appended to the journal ([`MobEvent::timestamp`]):
    /// stored with the event, so a later read of the journal reads the same
    /// time again.
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// The lifecycle fact.
    pub event: MemberLifecycleEvent,
}

/// One page of [`super::MobHandle::member_lifecycle_events`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemberLifecyclePage {
    /// The page's member lifecycle facts, in journal order.
    pub records: Vec<MemberLifecycleRecord>,
    /// The cursor to read the next page after. A page that filled its limit
    /// answers its last journal event, a lifecycle fact or not. A page that
    /// read every event after its cursor answers the larger of the page's
    /// own next (its last event, or the cursor it was asked for when it
    /// read none) and the journal's latest cursor as it was read before the
    /// page's events (a host's record's, when records are the journal's
    /// last rows): an event that lands between those two reads is in the
    /// page, and `next` is then that event's cursor. With nothing after the
    /// cursor it was asked for, `next` is that cursor: the last page for
    /// now.
    pub next: MobJournalCursor,
}

// ---------------------------------------------------------------------------
// Reads over the published machine state
// ---------------------------------------------------------------------------

/// Where `identity`'s member stands, or `None` when no member holds it. A
/// seated member always has a generation, a profile and a runtime mode, and
/// a bound session parses (MobMachine's own invariants): a missing or
/// malformed fact is a defect, answered as one, never filled in.
fn seated_member(
    state: &mob_dsl::MobMachineState,
    identity: &mob_dsl::AgentIdentity,
) -> Result<Option<EntryStanding>, MobError> {
    let Some(runtime_id) = state.identity_to_runtime.get(identity) else {
        return Ok(None);
    };
    let missing = |fact: &str| {
        MobError::Internal(format!(
            "seated member '{}' holds no {fact} in the machine state",
            identity.0
        ))
    };
    let generation = state
        .identity_runtime_generations
        .get(identity)
        .map(|generation| Generation::new(generation.0))
        .ok_or_else(|| missing("generation"))?;
    let session_id = state
        .member_session_bindings
        .get(identity)
        .map(|session| SessionId::parse(&session.0))
        .transpose()
        .map_err(|error| {
            MobError::Internal(format!(
                "seated member '{}' holds an invalid session binding: {error}",
                identity.0
            ))
        })?;
    let profile = state
        .member_profile_names
        .get(identity)
        .map(|profile| ProfileName::from(profile.as_str()))
        .ok_or_else(|| missing("profile"))?;
    let runtime_mode = state
        .member_runtime_modes
        .get(identity)
        .copied()
        .map(crate::MobRuntimeMode::from)
        .ok_or_else(|| missing("runtime mode"))?;
    let member = SeatedMember {
        generation,
        session_id,
        profile,
        runtime_mode,
        externally_addressable: state
            .externally_addressable_runtime_ids
            .contains(runtime_id),
    };
    Ok(Some(
        if state.member_state_markers.get(runtime_id) == Some(&mob_dsl::MobMemberState::Retiring) {
            EntryStanding::Retiring(member)
        } else {
            EntryStanding::Seated(member)
        },
    ))
}

fn broken_fact(
    state: &mob_dsl::MobMachineState,
    identity: &mob_dsl::AgentIdentity,
) -> Option<MemberBrokenFact> {
    state
        .member_restore_failures
        .get(identity)
        .map(|reason| MemberBrokenFact {
            reason: reason.clone(),
            code: state.member_restore_failure_codes.get(identity).cloned(),
        })
}

fn entry_view(
    state: &mob_dsl::MobMachineState,
    identity: &mob_dsl::AgentIdentity,
    origin: mob_dsl::IdentityEntryOrigin,
) -> Result<IdentityEntryView, MobError> {
    // Every entry is seated or unseated with a typed cause
    // (entry_is_seated_or_has_an_unseated_cause): an entry with neither is a
    // machine defect, answered as one, never as no entry.
    let standing = match seated_member(state, identity)? {
        Some(standing) => standing,
        None => state
            .identity_entry_unseated
            .get(identity)
            .copied()
            .map(|cause| EntryStanding::Unseated(UnseatedEntryCause::from_machine(cause)))
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "identity entry '{}' has neither a seated member nor an unseated cause in \
                     the machine state",
                    identity.0
                ))
            })?,
    };
    Ok(IdentityEntryView {
        identity: AgentIdentity::from(identity.0.as_str()),
        origin: IdentityEntryOrigin::from_machine(origin),
        standing,
        broken: broken_fact(state, identity),
        host_preparation: state
            .member_host_preparation_causes
            .get(identity)
            .copied()
            .map(HostPreparationCause::from_machine),
        rotation_in_flight: state
            .member_rotation_targets
            .get(identity)
            .copied()
            .map(super::RotationTarget::from_machine),
        archived_session: state
            .identity_entry_archived_sessions
            .get(identity)
            .map(|session| SessionId::parse(&session.0))
            .transpose()
            .map_err(|error| {
                MobError::Internal(format!(
                    "identity entry '{}' holds an invalid archived session record: {error}",
                    identity.0
                ))
            })?,
        wake_retrying: state
            .member_wake_retrying
            .get(identity)
            .copied()
            .map(MemberWakeRetryableKind::from_machine),
    })
}

/// Whether a member holds `identity` in one published machine state.
pub(crate) fn machine_seats(state: &mob_dsl::MobMachineState, identity: &AgentIdentity) -> bool {
    state
        .identity_to_runtime
        .contains_key(&mob_dsl::AgentIdentity::from_domain(identity))
}

/// Whether one published machine state holds `identity`'s member Broken:
/// its build was refused for good, and it serves nothing until its next
/// incarnation or the mob's next start.
pub(crate) fn machine_holds_broken(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> bool {
    broken_fact(state, &mob_dsl::AgentIdentity::from_domain(identity)).is_some()
}

/// [`super::MobHandle::identity_entry`] over one published machine state.
pub(crate) fn identity_entry_read(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Result<IdentityEntryRead, MobError> {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    // A name whose entry this build cannot read is reserved, whatever else
    // the machine records for it.
    if state.identity_entry_unreadable.contains(&dsl_identity) {
        return Ok(IdentityEntryRead::Unreadable {
            member: seated_member(state, &dsl_identity)?,
        });
    }
    if state.identity_entry_tombstones.contains(&dsl_identity) {
        return Ok(IdentityEntryRead::Removed);
    }
    if let Some(origin) = state.identity_entry_origins.get(&dsl_identity) {
        return Ok(IdentityEntryRead::Entry(entry_view(
            state,
            &dsl_identity,
            *origin,
        )?));
    }
    Ok(IdentityEntryRead::NotAnEntry {
        worker: seated_member(state, &dsl_identity)?.map(|standing| WorkerMember {
            standing,
            broken: broken_fact(state, &dsl_identity),
        }),
    })
}

/// [`super::MobHandle::identity_entries`] over one published machine state.
pub(crate) fn identity_entry_page(
    state: &mob_dsl::MobMachineState,
    after: Option<&AgentIdentity>,
    limit: usize,
) -> Result<IdentityEntryPage, MobError> {
    let limit = limit.clamp(1, IDENTITY_ENTRY_PAGE_MAX);
    let start = match after {
        Some(after) => Bound::Excluded(mob_dsl::AgentIdentity::from_domain(after)),
        None => Bound::Unbounded,
    };
    // The entries and the unreadable names, merged in identity order: an
    // unreadable name is listed once, as unreadable, even when the machine
    // records an origin for it.
    let mut origins = state
        .identity_entry_origins
        .range((start.clone(), Bound::Unbounded))
        .peekable();
    let mut unreadable = state
        .identity_entry_unreadable
        .range((start, Bound::Unbounded))
        .peekable();
    let mut page = IdentityEntryPage {
        entries: Vec::new(),
        unreadable: Vec::new(),
        next: None,
    };
    let mut last = None;
    for _ in 0..limit {
        let unreadable_first = match (origins.peek(), unreadable.peek()) {
            (None, None) => break,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (Some((entry, _)), Some(name)) => name <= entry,
        };
        if unreadable_first {
            let Some(name) = unreadable.next() else {
                break;
            };
            if origins.peek().is_some_and(|(entry, _)| *entry == name) {
                origins.next();
            }
            page.unreadable.push(AgentIdentity::from(name.0.as_str()));
            last = Some(name);
        } else {
            let Some((identity, origin)) = origins.next() else {
                break;
            };
            page.entries.push(entry_view(state, identity, *origin)?);
            last = Some(identity);
        }
    }
    if origins.peek().is_some() || unreadable.peek().is_some() {
        page.next = last.map(|identity| AgentIdentity::from(identity.0.as_str()));
    }
    Ok(page)
}

/// [`super::MobHandle::identity_tombstones`] over one published machine
/// state.
pub(crate) fn identity_tombstone_page(
    state: &mob_dsl::MobMachineState,
    after: Option<&AgentIdentity>,
    limit: usize,
) -> IdentityTombstonePage {
    let limit = limit.clamp(1, IDENTITY_ENTRY_PAGE_MAX);
    let start = match after {
        Some(after) => Bound::Excluded(mob_dsl::AgentIdentity::from_domain(after)),
        None => Bound::Unbounded,
    };
    let mut names = state
        .identity_entry_tombstones
        .range((start, Bound::Unbounded));
    let removed: Vec<AgentIdentity> = names
        .by_ref()
        .take(limit)
        .map(|name| AgentIdentity::from(name.0.as_str()))
        .collect();
    let next = if names.next().is_some() {
        removed.last().cloned()
    } else {
        None
    };
    IdentityTombstonePage { removed, next }
}

/// [`super::MobHandle::identity_census`] over one published machine state.
pub(crate) fn identity_census(
    state: &mob_dsl::MobMachineState,
) -> Result<IdentityCensus, MobError> {
    let mut census = IdentityCensus {
        tombstoned: state.identity_entry_tombstones.len(),
        unreadable: state.identity_entry_unreadable.len(),
        ..IdentityCensus::default()
    };
    for (identity, origin) in &state.identity_entry_origins {
        // An unreadable name is counted as unreadable alone.
        if state.identity_entry_unreadable.contains(identity) {
            continue;
        }
        let view = entry_view(state, identity, *origin)?;
        match view.origin {
            IdentityEntryOrigin::Declared => census.declared += 1,
            IdentityEntryOrigin::Created => census.created += 1,
        }
        match view.standing {
            EntryStanding::Seated(_) => census.seated += 1,
            EntryStanding::Retiring(_) => census.retiring += 1,
            EntryStanding::Unseated(UnseatedEntryCause::SeatOwed) => {
                census.unseated_by_cause.seat_owed += 1;
            }
            EntryStanding::Unseated(UnseatedEntryCause::HostedOnFirstUse) => {
                census.unseated_by_cause.hosted_on_first_use += 1;
            }
            EntryStanding::Unseated(UnseatedEntryCause::HeldCreation) => {
                census.unseated_by_cause.held_creation += 1;
            }
            EntryStanding::Unseated(UnseatedEntryCause::PreparationPending) => {
                census.unseated_by_cause.preparation_pending += 1;
            }
            EntryStanding::Unseated(UnseatedEntryCause::Archived) => {
                census.unseated_by_cause.archived += 1;
            }
        }
        if view.broken.is_some() {
            census.broken += 1;
        }
        if view.host_preparation.is_some() {
            census.host_preparations_owed += 1;
        }
        if view.rotation_in_flight.is_some() {
            census.rotation_in_flight += 1;
        }
    }
    Ok(census)
}

// ---------------------------------------------------------------------------
// The journal read
// ---------------------------------------------------------------------------

/// The member lifecycle fact one journal row records, if any.
fn member_lifecycle_event(kind: &MobEventKind) -> Option<MemberLifecycleEvent> {
    match kind {
        MobEventKind::MemberSpawned(spawned) => Some(MemberLifecycleEvent::Spawned {
            agent_identity: spawned.agent_identity.clone(),
            generation: spawned.generation,
            role: spawned.role.clone(),
            identity_entry: spawned.identity_entry(),
            history_unavailable: spawned.history_unavailable().cloned(),
            // The session the seat's journal effect named: the member binding
            // its row records, or, when the row's member ref carries none (a
            // placed member's: the host peer's ref), the session the row
            // records for the read.
            session_id: spawned
                .bridge_member_ref()
                .and_then(MemberRef::bridge_session_id)
                .or_else(|| spawned.seat_session())
                .cloned(),
            rotation: spawned.seat_rotation().cloned(),
        }),
        MobEventKind::MemberSessionBindingRecovered(recovered) => {
            recovered
                .identity_entry()
                .map(|origin| MemberLifecycleEvent::EntryAdopted {
                    agent_identity: recovered.agent_identity.clone(),
                    generation: recovered.agent_runtime_id.generation,
                    origin,
                })
        }
        MobEventKind::MemberRetirementStarted {
            agent_identity,
            generation,
            ..
        } => Some(MemberLifecycleEvent::RetirementStarted {
            agent_identity: agent_identity.clone(),
            generation: *generation,
            rotation: kind
                .retirement_rotation()
                .map(super::MemberRotationRecord::target),
            cause: kind.retirement_cause(),
        }),
        MobEventKind::MemberRetired {
            agent_identity,
            generation,
            role,
            facts,
            ..
        } => Some(MemberLifecycleEvent::Retired {
            agent_identity: agent_identity.clone(),
            generation: *generation,
            role: role.clone(),
            session_id: facts.session_id.clone(),
            identity_entry: facts.identity_entry,
            cause: facts.cause,
            rotation: facts.rotation.clone(),
            jobs_not_ended: facts.jobs_not_ended.clone(),
        }),
        MobEventKind::MemberReset {
            agent_identity,
            previous_generation,
            new_generation,
            ..
        } => Some(MemberLifecycleEvent::Reset {
            agent_identity: agent_identity.clone(),
            previous_generation: *previous_generation,
            new_generation: *new_generation,
        }),
        MobEventKind::MobReset => Some(MemberLifecycleEvent::MobReset),
        _ => None,
    }
}

/// One [`MemberLifecyclePage`] from the journal events a store poll after
/// `after` returned: `mob_id`'s member lifecycle facts, and the cursor of the
/// last event read.
pub(crate) fn member_lifecycle_page(
    mob_id: &MobId,
    after: MobJournalCursor,
    events: &[MobEvent],
) -> MemberLifecyclePage {
    let mut next = after;
    let mut records = Vec::new();
    for event in events {
        next = next.max(MobJournalCursor::new(event.cursor));
        if &event.mob_id != mob_id {
            continue;
        }
        if let Some(lifecycle) = member_lifecycle_event(&event.kind) {
            records.push(MemberLifecycleRecord {
                cursor: MobJournalCursor::new(event.cursor),
                timestamp: event.timestamp,
                event: lifecycle,
            });
        }
    }
    MemberLifecyclePage { records, next }
}

// ---------------------------------------------------------------------------
// The legacy adoption's observation
// ---------------------------------------------------------------------------

/// The legacy marks the spawn row of a member's incarnation carries
/// ([`legacy_roster_member`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LegacyRosterMarks {
    /// The durable-identity continuity marker.
    pub(crate) durable_identity: bool,
    /// The legacy identity label naming the member's own identity.
    pub(crate) own_identity_label: bool,
}

impl LegacyRosterMarks {
    /// Whether the spawn row carries a legacy mark at all. A member with
    /// neither is no legacy member under any of MobMachine's adoption rules,
    /// so a complete roster offers MobMachine only an unlisted member with
    /// one.
    pub(crate) fn any(self) -> bool {
        self.durable_identity || self.own_identity_label
    }
}

/// The shell's raw observation for MobMachine's legacy adoption
/// (`AdoptLegacyIdentityEntry`): the legacy marks on the spawn row of the
/// member's incarnation ([`legacy_roster_member`]), whether the declared
/// roster lists the identity (a host's own adoption names it, so it is
/// listed), and whether a host's identity intent row names it, readable or
/// not. MobMachine decides the adoption from it. The actor's adoption step
/// reads the identity's intent row from the identity store again, so an
/// adoption a host commits after this observation's read still names it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LegacyMemberObservation {
    pub(crate) marks: LegacyRosterMarks,
    pub(crate) listed: bool,
    pub(crate) intent_row: bool,
}

impl LegacyMemberObservation {
    /// The observation of the member `binding` holds, `listed` by the
    /// roster or not.
    pub(crate) fn of(binding: &super::MemberBinding, listed: bool) -> Self {
        Self {
            marks: legacy_roster_member(binding),
            listed,
            intent_row: matches!(
                binding.identity_management(),
                super::MemberIdentityManagement::IntentManaged
                    | super::MemberIdentityManagement::IntentUnreadable
            ),
        }
    }

    /// The observation of no member, `listed` or not: MobMachine answers
    /// that no member holds the identity.
    pub(crate) fn absent(listed: bool) -> Self {
        Self {
            listed,
            ..Self::default()
        }
    }
}

/// The legacy adoption's observation of one listed member, as the declared
/// apply's adoption decided on it: the generation of the member's
/// incarnation and the legacy marks on that incarnation's spawn row. The
/// identity's declaration carries it (`DeclareIdentityEntry`): a candidate
/// composition adopts nothing, and MobMachine decides the verdict it
/// reports an authoritative composition would give on the basis that
/// composition's adoption of the member gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservedLegacyMember {
    pub(crate) generation: crate::ids::Generation,
    pub(crate) marks: LegacyRosterMarks,
}

/// The shell's raw observation of a legacy roster member: whether the spawn
/// row of the binding's incarnation carries the durable-identity continuity
/// marker, and whether it carries the legacy identity label naming the
/// binding's own identity ([`names_member_id`]). The one place a label is
/// read as a lifecycle input; MobMachine decides the adoption from it
/// ([`super::MobHandle::adopt_legacy_identity_entry`]).
pub(crate) fn legacy_roster_member(binding: &super::MemberBinding) -> LegacyRosterMarks {
    LegacyRosterMarks {
        durable_identity: matches!(
            binding.continuity_intent(),
            super::SpawnContinuityIntent::DurableIdentity { .. }
        ),
        own_identity_label: binding
            .labels()
            .get(LEGACY_IDENTITY_LABEL)
            .is_some_and(|named| names_member_id(named, binding.identity())),
    }
}

/// The namespace of generated runtime aliases (`rt:{identity}:{generation}`):
/// a legacy identity label in it names no member.
const GENERATED_RUNTIME_ALIAS_PREFIX: &str = "rt:";

/// Whether a legacy identity label's value names the identity `member_id`
/// is the id of: it spells the member id itself, or the member id is the
/// label's name in the one encoding of a name into a member id
/// ([`crate::ids::member_id_for_name`]), so a label that spells the identity
/// (`team:alice`) and one that spells its member id (`mk--team_calice`) name
/// the same member. The label is a name, so it is encoded and never decoded
/// as if it were a member id: a name that begins with the encoding's marker
/// (`mk--ops`, seated as `mk--mk--ops`) names its own member and no other. As
/// the label's writer reads it, the value is trimmed, and an empty one or one
/// in the generated runtime-alias namespace names no member.
fn names_member_id(named: &str, member_id: &AgentIdentity) -> bool {
    let named = named.trim();
    if named.is_empty() || named.starts_with(GENERATED_RUNTIME_ALIAS_PREFIX) {
        return false;
    }
    named == member_id.as_str() || crate::ids::member_id_for_name(named) == member_id.as_str()
}

/// The machine's adoption verdict as the handle's answer; `None` for
/// [`mob_dsl::LegacyIdentityEntryAdoptionKind::MobNotRunning`] (answered as
/// an invalid transition) and [`mob_dsl::LegacyIdentityEntryAdoptionKind::StaleObservation`]
/// (observed again).
pub(crate) fn legacy_adoption_answer(
    verdict: mob_dsl::LegacyIdentityEntryAdoptionKind,
) -> Option<LegacyIdentityEntryAdoption> {
    match verdict {
        mob_dsl::LegacyIdentityEntryAdoptionKind::Adopted => {
            Some(LegacyIdentityEntryAdoption::Adopted)
        }
        mob_dsl::LegacyIdentityEntryAdoptionKind::AlreadyAnEntry => {
            Some(LegacyIdentityEntryAdoption::AlreadyAnEntry)
        }
        mob_dsl::LegacyIdentityEntryAdoptionKind::NameHeldByWorker => {
            Some(LegacyIdentityEntryAdoption::NameHeldByWorker)
        }
        // A listed observation is never retired unadopted: a host's own
        // adoption reads such a verdict as not adoptable.
        mob_dsl::LegacyIdentityEntryAdoptionKind::NotAdoptable
        | mob_dsl::LegacyIdentityEntryAdoptionKind::RetireUnadopted => {
            Some(LegacyIdentityEntryAdoption::NotAdoptable)
        }
        mob_dsl::LegacyIdentityEntryAdoptionKind::NotSeated => {
            Some(LegacyIdentityEntryAdoption::NotSeated)
        }
        mob_dsl::LegacyIdentityEntryAdoptionKind::NonAuthoritative => {
            Some(LegacyIdentityEntryAdoption::NonAuthoritative)
        }
        mob_dsl::LegacyIdentityEntryAdoptionKind::StaleObservation
        | mob_dsl::LegacyIdentityEntryAdoptionKind::MobNotRunning => None,
    }
}

/// The entry origins a published state records, by identity: the projection
/// the member rows of a spawn, a seat and a rotation read their
/// `identity_entry` from.
pub(crate) fn machine_entry_origin(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Option<IdentityEntryOrigin> {
    state
        .identity_entry_origins
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
        .copied()
        .map(IdentityEntryOrigin::from_machine)
}

// ---------------------------------------------------------------------------
// What a retirement's journal rows record
// ---------------------------------------------------------------------------

/// Why `identity`'s retirement started or ended, as its journal rows record
/// it, read from `state`, MobMachine's state before the step that writes the
/// row: [`MemberRetirementCause::Unlisted`] while the declared apply's seal,
/// or the one-entry unlist, marks the identity's entry
/// (`identity_entry_retiring`), and [`MemberRetirementCause::HostAdopted`]
/// while a host's adoption takes it over (`identity_entry_adopting`). Each
/// marks only a member whose retirement has not started and whose spawn is
/// not in flight, and nothing drops the mark of one whose retirement has, so
/// the start row and the end's row read the same mark, and the end of a
/// marked retirement ends the entry. The one reader of the marks for the journal:
/// the start row and the plain terminal row read it here. A rotation's
/// terminal keeps the identity's standing and records no cause.
pub(crate) fn stored_retirement_cause(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Option<MemberRetirementCause> {
    let identity = mob_dsl::AgentIdentity::from_domain(identity);
    if state.identity_entry_retiring.contains(&identity) {
        Some(MemberRetirementCause::Unlisted)
    } else if state.identity_entry_adopting.contains(&identity) {
        Some(MemberRetirementCause::HostAdopted)
    } else if state.identity_entry_removing.contains(&identity) {
        Some(MemberRetirementCause::Removed)
    } else if state.identity_entry_archiving.contains(&identity) {
        Some(MemberRetirementCause::Archived)
    } else {
        None
    }
}

/// Whether `identity`'s ending is owed and its member's retirement has not
/// started: a removal or an archive MobMachine marked (live, or recovered at
/// a start from the identity's row) whose member is seated and not retiring.
/// The shell then retires the member, with the mark's cause.
pub(crate) fn entry_ending_owed(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> bool {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    (state.identity_entry_removing.contains(&dsl_identity)
        || state.identity_entry_archiving.contains(&dsl_identity))
        && state
            .identity_to_runtime
            .get(&dsl_identity)
            .is_some_and(|runtime| {
                state.member_state_markers.get(runtime) != Some(&mob_dsl::MobMemberState::Retiring)
            })
}

/// Every identity whose ending is owed ([`entry_ending_owed`]), in identity
/// order.
pub(crate) fn owed_entry_endings(state: &mob_dsl::MobMachineState) -> Vec<AgentIdentity> {
    state
        .identity_entry_removing
        .iter()
        .chain(state.identity_entry_archiving.iter())
        .map(|identity| AgentIdentity::from(identity.0.as_str()))
        .filter(|identity| entry_ending_owed(state, identity))
        .collect()
}

/// The refusal of a delivery to `identity` when no member holds it: an
/// archived identity's ([`MobError::IdentityArchived`]), one awaiting its
/// host's preparation (retryable,
/// [`crate::MemberWakeRefusal::HostPreparationPending`]), and otherwise no
/// such member.
pub(crate) fn unseated_delivery_refusal(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> MobError {
    match state
        .identity_entry_unseated
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
    {
        Some(mob_dsl::UnseatedEntryCause::Archived) => MobError::IdentityArchived {
            member_id: identity.clone(),
        },
        Some(mob_dsl::UnseatedEntryCause::PreparationPending) => MobError::MemberWakeRefused {
            member_id: identity.clone(),
            refusal: crate::MemberWakeRefusal::HostPreparationPending,
        },
        _ => MobError::MemberNotFound(identity.clone()),
    }
}

/// The session a retirement's `MemberRetired` journal effect names, as its
/// row records it.
pub(crate) fn retired_session(
    session_id: Option<&mob_dsl::SessionId>,
) -> Result<Option<SessionId>, MobError> {
    session_id
        .map(|session| {
            SessionId::parse(&session.0).map_err(|error| {
                MobError::Internal(format!(
                    "a retirement's journal effect names an invalid session id '{}': {error}",
                    session.0
                ))
            })
        })
        .transpose()
}

/// What the terminal row of a plain retirement (a retire's end, or a
/// destroy's) records for the journal read: the session its `MemberRetired`
/// journal effect names (`session_id`, none for a peer-only member), and the
/// cause and the identity entry read from `state`, MobMachine's state before
/// the step, which may end the entry. The cause and the entry are the
/// incarnation's only while the identity is bound to it
/// (`agent_runtime_id`): the end of a stale runtime, one its identity is no
/// longer bound to (MobMachine's stale-runtime terminal arms, which touch no
/// entry state), names neither. No rotation ended it.
pub(crate) fn plain_retirement_facts(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
    session_id: Option<&mob_dsl::SessionId>,
) -> Result<crate::event::MemberRetiredFacts, MobError> {
    let bound = state
        .identity_to_runtime
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
        == Some(&mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id));
    let (cause, identity_entry) = if bound {
        (
            stored_retirement_cause(state, identity),
            machine_entry_origin(state, identity),
        )
    } else {
        (None, None)
    };
    Ok(crate::event::MemberRetiredFacts::new(
        retired_session(session_id)?,
        cause,
        identity_entry,
        None,
    ))
}

/// Whether the end of a plain retirement of `identity`'s incarnation
/// `agent_runtime_id` ends the identity itself, read from `state`,
/// MobMachine's state before the terminal step: the identity is bound to
/// the retiring incarnation, no respawn holds it for a successor, and it is
/// no identity entry the retirement keeps (an entry outlives a retirement
/// that neither unlists nor removes it). The identity's tool grants end with
/// it, with those of the session the retirement archives, so a name created
/// again later inherits none. A rotation's terminal, which seats the next
/// incarnation, is not a plain retirement. The other ends of an identity are
/// MobMachine's to name (its `IdentityEnded` effect), but for the reset's,
/// which ends every identity the mob held. The end also moves the identity's
/// life marker on the terminal step (MobMachine's `EndIdentityLife`), and its
/// row records it for the replay.
pub(crate) fn retirement_ends_identity(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
) -> bool {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    let bound = state.identity_to_runtime.get(&dsl_identity)
        == Some(&mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id));
    if !bound || state.pending_respawn_topology.contains(&dsl_identity) {
        return false;
    }
    machine_entry_origin(state, identity).is_none()
        || matches!(
            stored_retirement_cause(state, identity),
            Some(MemberRetirementCause::Unlisted | MemberRetirementCause::Removed)
        )
}

/// An identity's life marker in its mob, MobMachine's: the mob's resets over
/// its whole journal, and the ends of the identity's lives since the last
/// reset. It moves at every end of the identity (the end of a retirement
/// that ends it, the one-entry unlist or the removal of its entry, a respawn
/// abandoned after its old member's archive, a reset of the mob) and at
/// nothing else: a respawn keeps it. A tool grant request for a member
/// identity records it ([`Self::token`]), and an approval executed after it
/// moved issues nothing. Read through [`super::MobHandle::identity_life`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdentityLife {
    resets: u64,
    ends: u64,
}

impl IdentityLife {
    /// `identity`'s marker in `state`.
    pub(crate) fn of(state: &mob_dsl::MobMachineState, identity: &AgentIdentity) -> Self {
        Self {
            resets: state.identity_life_resets,
            ends: state
                .identity_life_ends
                .get(&mob_dsl::AgentIdentity::from_domain(identity))
                .copied()
                .unwrap_or(0),
        }
    }

    /// The marker as a token, `{resets}.{ends}`: two equal tokens of one
    /// identity in one mob incarnation name one life.
    #[must_use]
    pub fn token(&self) -> String {
        format!("{}.{}", self.resets, self.ends)
    }

    /// The marker a token names; `None` for a text [`Self::token`] does not
    /// write.
    pub(crate) fn from_token(token: &str) -> Option<Self> {
        let (resets, ends) = token.split_once('.')?;
        let marker = Self {
            resets: resets.parse().ok()?,
            ends: ends.parse().ok()?,
        };
        (marker.token() == token).then_some(marker)
    }
}

/// What the row of `rotate_member`'s fresh life of an identity no member
/// holds names ([`SeatRotation::FreshLifeAfter`]): the incarnation it
/// follows, the generation MobMachine retains for the identity
/// (`identity_runtime_generations`, which a retirement keeps) in `state`, the
/// machine state before the step that seats the fresh life, whose seat arm
/// mints the next generation from it. None for an identity no incarnation
/// preceded since the mob's last reset.
pub(crate) fn fresh_life_rotation(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Option<SeatRotation> {
    state
        .identity_runtime_generations
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
        .map(|generation| SeatRotation::fresh_life_after(Generation::new(generation.0)))
}

/// What the row of a spawn that takes MobMachine's respawn hold names
/// ([`SeatRotation::RespawnAfter`]): the incarnation the respawn retired,
/// the generation MobMachine retains for the identity in `state`, the
/// machine state before the spawn's membership step, which takes the hold
/// (`pending_respawn_topology`: a respawn's retirement, or an identity
/// reconcile's, installs it at its start and keeps it at its end, for its
/// successor). None when the machine holds no respawn for the identity.
pub(crate) fn respawn_rotation(
    state: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Option<SeatRotation> {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    if !state.pending_respawn_topology.contains(&dsl_identity) {
        return None;
    }
    state
        .identity_runtime_generations
        .get(&dsl_identity)
        .map(|generation| SeatRotation::respawn_after(Generation::new(generation.0)))
}

/// The link a rotation's terminal step journals on both of its rows, as
/// MobMachine decided it: the rotation's target, which the machine recorded
/// at the rotation's start and the step consumes (`member_rotation_targets`
/// in `before`, the state before the step), and the incarnation and role the
/// step seated (`identity_runtime_generations` and `member_profile_names` in
/// `after`, the step's own state). A fact missing from either state is a
/// defect, answered as one.
pub(crate) fn rotation_link(
    before: &mob_dsl::MobMachineState,
    after: &mob_dsl::MobMachineState,
    identity: &AgentIdentity,
) -> Result<RetiredRotation, MobError> {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
    let missing = |fact: &str| {
        MobError::Internal(format!(
            "the rotation of '{identity}' holds no {fact} in the machine state"
        ))
    };
    let target = before
        .member_rotation_targets
        .get(&dsl_identity)
        .copied()
        .map(super::RotationTarget::from_machine)
        .ok_or_else(|| missing("target"))?;
    let successor = after
        .identity_runtime_generations
        .get(&dsl_identity)
        .map(|generation| Generation::new(generation.0))
        .ok_or_else(|| missing("seated generation"))?;
    let successor_role = after
        .member_profile_names
        .get(&dsl_identity)
        .map(|profile| ProfileName::from(profile.as_str()))
        .ok_or_else(|| missing("seated role"))?;
    Ok(RetiredRotation::new(target, successor, successor_role))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::MemberSpawnedEvent;
    use crate::ids::{AgentRuntimeId, FenceToken};
    use crate::runtime::{
        MemberBinding, MemberBindingState, MemberIdentityManagement, SpawnContinuityIntent,
    };

    fn binding(
        identity: &str,
        continuity_intent: SpawnContinuityIntent,
        label: Option<&str>,
    ) -> MemberBinding {
        let binding = MemberBinding::for_test(
            AgentIdentity::from(identity),
            Generation::new(0),
            Some(SessionId::new()),
            MemberBindingState::Live,
            ProfileName::from("worker"),
            continuity_intent,
            MemberIdentityManagement::CommandDriven,
        );
        match label {
            Some(named) => binding.with_labels(std::collections::BTreeMap::from([(
                LEGACY_IDENTITY_LABEL.to_string(),
                named.to_string(),
            )])),
            None => binding,
        }
    }

    /// The legacy observation reads the durable-identity continuity marker,
    /// or the legacy label naming the member's own identity, and nothing
    /// else.
    #[test]
    fn the_legacy_observation_reads_the_marker_or_the_own_identity_label() {
        let durable = SpawnContinuityIntent::DurableIdentity {
            continuity_key: "legacy".to_string(),
        };
        assert_eq!(
            legacy_roster_member(&binding("legacy", durable.clone(), None)),
            LegacyRosterMarks {
                durable_identity: true,
                own_identity_label: false,
            }
        );
        assert_eq!(
            legacy_roster_member(&binding(
                "legacy",
                SpawnContinuityIntent::Ephemeral,
                Some("legacy"),
            )),
            LegacyRosterMarks {
                durable_identity: false,
                own_identity_label: true,
            }
        );
        assert_eq!(
            legacy_roster_member(&binding("legacy", durable, Some("legacy"))),
            LegacyRosterMarks {
                durable_identity: true,
                own_identity_label: true,
            }
        );
        for unmarked in [
            binding(
                "worker",
                SpawnContinuityIntent::Ephemeral,
                Some("someone-else"),
            ),
            binding("worker", SpawnContinuityIntent::Ephemeral, None),
        ] {
            assert!(!legacy_roster_member(&unmarked).any(), "{unmarked:?}");
        }
    }

    /// The observation MobMachine's adoption decides from carries the
    /// member's marks, the roster's listing as given, and whether a host's
    /// intent row names the identity, readable or not. MobMachine applies
    /// the rule (see the machine's adoption rows).
    #[test]
    fn the_adoption_observation_reads_the_marks_the_listing_and_the_intent_row() {
        let durable = || SpawnContinuityIntent::DurableIdentity {
            continuity_key: "legacy".to_string(),
        };
        let managed = |management: MemberIdentityManagement| {
            MemberBinding::for_test(
                AgentIdentity::from("legacy"),
                Generation::new(0),
                Some(SessionId::new()),
                MemberBindingState::Live,
                ProfileName::from("worker"),
                durable(),
                management,
            )
            .with_labels(std::collections::BTreeMap::from([(
                LEGACY_IDENTITY_LABEL.to_string(),
                "legacy".to_string(),
            )]))
        };
        let both = LegacyRosterMarks {
            durable_identity: true,
            own_identity_label: true,
        };
        for listed in [true, false] {
            assert_eq!(
                LegacyMemberObservation::of(
                    &managed(MemberIdentityManagement::CommandDriven),
                    listed
                ),
                LegacyMemberObservation {
                    marks: both,
                    listed,
                    intent_row: false,
                }
            );
        }
        for management in [
            MemberIdentityManagement::IntentManaged,
            MemberIdentityManagement::IntentUnreadable,
        ] {
            assert!(
                LegacyMemberObservation::of(&managed(management), false).intent_row,
                "{management:?}"
            );
        }
        assert_eq!(
            LegacyMemberObservation::absent(true),
            LegacyMemberObservation {
                marks: LegacyRosterMarks::default(),
                listed: true,
                intent_row: false,
            }
        );
    }

    /// The legacy label names the member when it spells the identity the
    /// member id encodes, as when it spells the member id itself (both read
    /// in the one encoding of a name into a member id); another identity's
    /// name does not, nor does a name that merely resembles the encoding.
    #[test]
    fn the_legacy_label_names_the_identity_its_member_id_encodes() {
        let member_id = crate::ids::member_id_for_name("team:alice").into_owned();
        assert_eq!(member_id, "mk--team_calice");
        let labelled = |named: &str| {
            legacy_roster_member(&binding(
                &member_id,
                SpawnContinuityIntent::Ephemeral,
                Some(named),
            ))
            .own_identity_label
        };
        for named in ["team:alice", "mk--team_calice"] {
            assert!(labelled(named), "{named}");
        }
        for named in ["team:bob", "team_calice", "mk--team_cbob"] {
            assert!(!labelled(named), "{named}");
        }
    }

    /// The label is a name, encoded and never decoded as a member id: a name
    /// that begins with the encoding's marker names its own member
    /// (`mk--reserved`, seated as `mk--mk--reserved`), never the member the
    /// rest of it spells (`mk--worker-1` does not name `worker-1`). The value
    /// is trimmed, as its writer reads it; an empty one, or one in the
    /// generated runtime-alias namespace, names no member.
    ///
    /// RED (`RED-F2-decoded-label.patch`): decode the label as if it were a
    /// member id: `mk--reserved` no longer names its member, and
    /// `mk--worker-1` names `worker-1`.
    #[test]
    fn the_legacy_label_is_read_as_a_name_never_as_a_member_id() {
        let labelled = |member_id: &str, named: &str| {
            legacy_roster_member(&binding(
                member_id,
                SpawnContinuityIntent::Ephemeral,
                Some(named),
            ))
            .own_identity_label
        };
        let reserved = crate::ids::member_id_for_name("mk--reserved").into_owned();
        assert_eq!(reserved, "mk--mk--reserved");
        assert!(labelled(&reserved, "mk--reserved"));
        assert!(!labelled("worker-1", "mk--worker-1"));
        assert!(labelled("mk--team_calice", " team:alice "));
        let empty = crate::ids::member_id_for_name("").into_owned();
        for named in ["", "   "] {
            assert!(!labelled(&empty, named), "{named:?}");
        }
        let alias = crate::ids::member_id_for_name("rt:alice:3").into_owned();
        assert!(!labelled(&alias, "rt:alice:3"));
    }

    /// The machine's two verdicts that are not answers (a stale observation
    /// is observed again, a mob that is not running is refused) map to none.
    #[test]
    fn the_adoption_answer_maps_every_verdict() {
        use mob_dsl::LegacyIdentityEntryAdoptionKind as Kind;
        for (verdict, answer) in [
            (Kind::Adopted, Some(LegacyIdentityEntryAdoption::Adopted)),
            (
                Kind::AlreadyAnEntry,
                Some(LegacyIdentityEntryAdoption::AlreadyAnEntry),
            ),
            (
                Kind::NameHeldByWorker,
                Some(LegacyIdentityEntryAdoption::NameHeldByWorker),
            ),
            (
                Kind::NotAdoptable,
                Some(LegacyIdentityEntryAdoption::NotAdoptable),
            ),
            (
                Kind::NotSeated,
                Some(LegacyIdentityEntryAdoption::NotSeated),
            ),
            (
                Kind::NonAuthoritative,
                Some(LegacyIdentityEntryAdoption::NonAuthoritative),
            ),
            (Kind::StaleObservation, None),
            (Kind::MobNotRunning, None),
        ] {
            assert_eq!(legacy_adoption_answer(verdict), answer, "{verdict:?}");
        }
    }

    /// Seat `name` as MobMachine seats a member (its runtime, generation,
    /// profile and runtime mode), an identity entry when `entry`.
    fn seat(state: &mut mob_dsl::MobMachineState, name: &str, entry: bool) {
        let identity = mob_dsl::AgentIdentity::from(name);
        state.identity_to_runtime.insert(
            identity.clone(),
            mob_dsl::AgentRuntimeId::from(format!("{name}:0")),
        );
        state
            .identity_runtime_generations
            .insert(identity.clone(), mob_dsl::Generation(0));
        state
            .member_profile_names
            .insert(identity.clone(), "worker".to_string());
        state.member_runtime_modes.insert(
            identity.clone(),
            mob_dsl::SpawnPolicyRuntimeMode::TurnDriven,
        );
        if entry {
            state
                .identity_entry_origins
                .insert(identity, mob_dsl::IdentityEntryOrigin::Declared);
        }
    }

    /// Entries page in identity order, the next page starting after the
    /// last identity of the previous one; a worker is never listed, and the
    /// census counts entries only.
    #[test]
    fn entries_page_in_identity_order_and_the_census_counts_entries_only() {
        let mut state = mob_dsl::MobMachineState::default();
        for name in ["entry-c", "entry-a", "entry-b"] {
            seat(&mut state, name, true);
        }
        seat(&mut state, "worker", false);
        let first = identity_entry_page(&state, None, 2).expect("the first page");
        assert_eq!(
            first
                .entries
                .iter()
                .map(|entry| entry.identity.as_str().to_string())
                .collect::<Vec<_>>(),
            vec!["entry-a", "entry-b"]
        );
        assert_eq!(first.next, Some(AgentIdentity::from("entry-b")));
        let second = identity_entry_page(&state, first.next.as_ref(), 2).expect("the second page");
        assert_eq!(second.entries.len(), 1);
        assert_eq!(second.entries[0].identity, AgentIdentity::from("entry-c"));
        assert_eq!(second.next, None);
        assert_eq!(
            identity_entry_page(&state, None, 0)
                .expect("a page")
                .entries
                .len(),
            1,
            "a zero limit reads one entry"
        );
        let census = identity_census(&state).expect("the census");
        assert_eq!((census.declared, census.seated, census.retiring), (3, 3, 0));
        assert!(matches!(
            identity_entry_read(&state, &AgentIdentity::from("worker")),
            Ok(IdentityEntryRead::NotAnEntry { worker: Some(_) })
        ));
        assert!(matches!(
            identity_entry_read(&state, &AgentIdentity::from("nobody")),
            Ok(IdentityEntryRead::NotAnEntry { worker: None })
        ));
    }

    /// An entry reads the kind of the retryable failure its member's last
    /// wake ended with, one public kind for each machine kind and each under
    /// its own token, and reads none where the machine holds none.
    #[test]
    fn an_entry_reads_why_its_members_last_wake_ended_retryable() {
        for (machine, public, token) in [
            (
                mob_dsl::MemberWakeRetryableKind::ResumeGateUnavailable,
                MemberWakeRetryableKind::ResumeGateUnavailable,
                "resume_gate_unavailable",
            ),
            (
                mob_dsl::MemberWakeRetryableKind::HostingClaimHeld,
                MemberWakeRetryableKind::HostingClaimHeld,
                "hosting_claim_held",
            ),
            (
                mob_dsl::MemberWakeRetryableKind::WakeTimedOut,
                MemberWakeRetryableKind::WakeTimedOut,
                "wake_timed_out",
            ),
            (
                mob_dsl::MemberWakeRetryableKind::BuildPreparationRefused,
                MemberWakeRetryableKind::BuildPreparationRefused,
                "build_preparation_refused",
            ),
        ] {
            let mut state = mob_dsl::MobMachineState::default();
            seat(&mut state, "retrying", true);
            seat(&mut state, "steady", true);
            state
                .member_wake_retrying
                .insert(mob_dsl::AgentIdentity::from("retrying"), machine);
            let page =
                identity_entry_page(&state, None, IDENTITY_ENTRY_PAGE_MAX).expect("the page");
            assert_eq!(
                page.entries
                    .iter()
                    .map(|entry| (entry.identity.as_str().to_string(), entry.wake_retrying))
                    .collect::<Vec<_>>(),
                vec![
                    ("retrying".to_string(), Some(public)),
                    ("steady".to_string(), None),
                ],
                "{machine:?}"
            );
            assert!(
                matches!(
                    identity_entry_read(&state, &AgentIdentity::from("retrying")),
                    Ok(IdentityEntryRead::Entry(entry)) if entry.wake_retrying == Some(public)
                ),
                "{machine:?}"
            );
            assert_eq!(
                serde_json::to_value(public).expect("the kind serializes"),
                serde_json::json!(token)
            );
        }
    }

    /// A machine fact the reads need that is missing is a defect, answered
    /// as one: an entry with no seated member is not read as no entry, and a
    /// seated member's missing profile or runtime mode is not filled in.
    #[test]
    fn the_entry_reads_fill_in_no_missing_machine_fact() {
        let mut memberless = mob_dsl::MobMachineState::default();
        memberless.identity_entry_origins.insert(
            mob_dsl::AgentIdentity::from("memberless"),
            mob_dsl::IdentityEntryOrigin::Declared,
        );
        for read in [
            identity_entry_read(&memberless, &AgentIdentity::from("memberless")).map(|_| ()),
            identity_entry_page(&memberless, None, IDENTITY_ENTRY_PAGE_MAX).map(|_| ()),
            identity_census(&memberless).map(|_| ()),
        ] {
            assert!(matches!(read, Err(MobError::Internal(_))), "{read:?}");
        }

        for fact in ["profile", "runtime mode", "generation"] {
            let mut state = mob_dsl::MobMachineState::default();
            seat(&mut state, "entry", true);
            seat(&mut state, "worker", false);
            match fact {
                "profile" => state.member_profile_names.clear(),
                "runtime mode" => state.member_runtime_modes.clear(),
                _ => state.identity_runtime_generations.clear(),
            }
            for name in ["entry", "worker"] {
                let read = identity_entry_read(&state, &AgentIdentity::from(name));
                assert!(
                    matches!(&read, Err(MobError::Internal(reason)) if reason.contains(fact)),
                    "{name} without its {fact}: {read:?}"
                );
            }
        }
    }

    /// An entry no member holds stands unseated for its machine cause, and
    /// the census counts the unseated entries by cause; the host preparation
    /// an entry owes is read with it.
    #[test]
    fn an_unseated_entry_stands_for_its_cause_and_the_census_counts_each_cause() {
        let mut state = mob_dsl::MobMachineState::default();
        seat(&mut state, "seated", true);
        state.member_host_preparation_causes.insert(
            mob_dsl::AgentIdentity::from("seated"),
            mob_dsl::HostPreparationCause::RoleMigrationUndeclared,
        );
        let unseated = [
            (
                "owed",
                mob_dsl::UnseatedEntryCause::SeatOwed,
                UnseatedEntryCause::SeatOwed,
            ),
            (
                "hosted",
                mob_dsl::UnseatedEntryCause::HostedOnFirstUse,
                UnseatedEntryCause::HostedOnFirstUse,
            ),
            (
                "held",
                mob_dsl::UnseatedEntryCause::HeldCreation,
                UnseatedEntryCause::HeldCreation,
            ),
            (
                "preparing",
                mob_dsl::UnseatedEntryCause::PreparationPending,
                UnseatedEntryCause::PreparationPending,
            ),
        ];
        for (name, machine_cause, _) in unseated {
            let identity = mob_dsl::AgentIdentity::from(name);
            let origin = if machine_cause == mob_dsl::UnseatedEntryCause::PreparationPending {
                mob_dsl::IdentityEntryOrigin::Created
            } else {
                mob_dsl::IdentityEntryOrigin::Declared
            };
            state
                .identity_entry_origins
                .insert(identity.clone(), origin);
            state
                .identity_entry_unseated
                .insert(identity, machine_cause);
        }
        for (name, _, cause) in unseated {
            let read = identity_entry_read(&state, &AgentIdentity::from(name));
            assert!(
                matches!(
                    &read,
                    Ok(IdentityEntryRead::Entry(view))
                        if view.standing == EntryStanding::Unseated(cause)
                            && view.host_preparation.is_none()
                ),
                "{name}: {read:?}"
            );
        }
        let read = identity_entry_read(&state, &AgentIdentity::from("seated"));
        assert!(
            matches!(
                &read,
                Ok(IdentityEntryRead::Entry(view))
                    if view.host_preparation == Some(HostPreparationCause::RoleMigrationUndeclared)
            ),
            "{read:?}"
        );
        let census = identity_census(&state).expect("the census");
        assert_eq!((census.declared, census.created, census.seated), (4, 1, 1));
        assert_eq!(
            census.unseated_by_cause,
            UnseatedEntryCounts {
                seat_owed: 1,
                hosted_on_first_use: 1,
                held_creation: 1,
                preparation_pending: 1,
                archived: 0,
            }
        );
        assert_eq!(census.host_preparations_owed, 1);
        assert!(census.is_complete());
    }

    /// A reserved name reads as what reserves it, never as an entry or a
    /// worker: an unreadable name with the standing of the member that holds
    /// it (even when the machine records an origin for it), and a removed
    /// created entry's name as removed. The page lists an unreadable name
    /// among the unreadable ones, in identity order, and never a removed
    /// one; the census counts both apart and is incomplete while a name is
    /// unreadable.
    #[test]
    fn a_reserved_name_reads_unreadable_or_removed_and_the_census_is_incomplete() {
        let mut state = mob_dsl::MobMachineState::default();
        seat(&mut state, "entry-a", true);
        seat(&mut state, "unreadable-member", false);
        seat(&mut state, "unreadable-entry", true);
        for name in ["unreadable-member", "unreadable-entry", "unreadable-free"] {
            state
                .identity_entry_unreadable
                .insert(mob_dsl::AgentIdentity::from(name));
        }
        state
            .identity_entry_tombstones
            .insert(mob_dsl::AgentIdentity::from("removed"));

        for (name, seated) in [
            ("unreadable-member", true),
            ("unreadable-entry", true),
            ("unreadable-free", false),
        ] {
            let read = identity_entry_read(&state, &AgentIdentity::from(name));
            assert!(
                matches!(
                    &read,
                    Ok(IdentityEntryRead::Unreadable { member })
                        if member.is_some() == seated
                ),
                "{name}: {read:?}"
            );
        }
        assert_eq!(
            identity_entry_read(&state, &AgentIdentity::from("removed")).expect("a read"),
            IdentityEntryRead::Removed
        );

        let first = identity_entry_page(&state, None, 2).expect("the first page");
        assert_eq!(
            first
                .entries
                .iter()
                .map(|entry| entry.identity.as_str())
                .collect::<Vec<_>>(),
            vec!["entry-a"]
        );
        assert_eq!(
            first.unreadable,
            vec![AgentIdentity::from("unreadable-entry")]
        );
        assert_eq!(first.next, Some(AgentIdentity::from("unreadable-entry")));
        let second = identity_entry_page(&state, first.next.as_ref(), 2).expect("the second page");
        assert!(second.entries.is_empty());
        assert_eq!(
            second.unreadable,
            vec![
                AgentIdentity::from("unreadable-free"),
                AgentIdentity::from("unreadable-member"),
            ]
        );
        assert_eq!(second.next, None);

        let census = identity_census(&state).expect("the census");
        assert_eq!((census.declared, census.seated), (1, 1));
        assert_eq!((census.tombstoned, census.unreadable), (1, 3));
        assert!(!census.is_complete());
    }

    /// Every retirement cause round-trips through its stored token, and a
    /// token this build does not know reads as no cause: the reading a
    /// release that predates a cause gives its rows (0.9.10 reads
    /// `host_adopted` so, and replays the retirement as one the seal did not
    /// start; see the upgrading guide's rollback to 0.9.10).
    #[test]
    fn a_retirement_cause_round_trips_through_its_stored_token() {
        for (cause, token) in [
            (MemberRetirementCause::Unlisted, "unlisted"),
            (MemberRetirementCause::Removed, "removed"),
            (MemberRetirementCause::Archived, "archived"),
            (MemberRetirementCause::HostAdopted, "host_adopted"),
        ] {
            assert_eq!(cause.as_stored(), token);
            assert_eq!(MemberRetirementCause::from_stored(token), Some(cause));
        }
        assert_eq!(MemberRetirementCause::from_stored("a_later_cause"), None);
    }

    /// The lifecycle page keeps the mob's member lifecycle facts in journal
    /// order, each with the time its event was appended, and answers the
    /// cursor of the last event it read, a lifecycle fact or not.
    #[test]
    fn the_lifecycle_page_keeps_the_mobs_lifecycle_facts() {
        let mob = MobId::from("lifecycle-mob");
        let other = MobId::from("other-mob");
        let identity = AgentIdentity::from("entry");
        let spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(0),
            FenceToken::new(1),
            AgentRuntimeId::new(identity.clone(), Generation::new(0)),
            ProfileName::from("worker"),
        )
        .with_identity_entry(Some(IdentityEntryOrigin::Declared));
        // Each event appended at its own time: the page carries it.
        let appended_at = |cursor: u64| {
            chrono::DateTime::from_timestamp_millis(1_790_000_000_000 + cursor as i64 * 1_000)
                .expect("a representable time")
        };
        let event = |cursor: u64, mob_id: &MobId, kind: MobEventKind| MobEvent {
            cursor,
            timestamp: appended_at(cursor),
            mob_id: mob_id.clone(),
            kind,
        };
        let events = [
            event(3, &mob, MobEventKind::MemberSpawned(spawned)),
            event(4, &other, MobEventKind::MobReset),
            event(5, &mob, MobEventKind::MobCompleted),
            event(
                6,
                &mob,
                MobEventKind::MemberRetired {
                    agent_identity: identity.clone(),
                    generation: Generation::new(0),
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            ),
        ];
        let page = member_lifecycle_page(&mob, MobJournalCursor::new(2), &events);
        assert_eq!(page.next, MobJournalCursor::new(6));
        assert_eq!(
            page.records
                .iter()
                .map(|record| (record.cursor, record.timestamp))
                .collect::<Vec<_>>(),
            vec![
                (MobJournalCursor::new(3), appended_at(3)),
                (MobJournalCursor::new(6), appended_at(6))
            ],
            "each record carries its event's cursor and the time it was appended"
        );
        assert!(matches!(
            &page.records[0].event,
            MemberLifecycleEvent::Spawned {
                identity_entry: Some(IdentityEntryOrigin::Declared),
                ..
            }
        ));
        let empty = member_lifecycle_page(&mob, MobJournalCursor::new(6), &[]);
        assert_eq!(empty.next, MobJournalCursor::new(6));
        assert!(empty.records.is_empty());
    }

    /// The journal read answers what a row records of the facts MobMachine
    /// decided: a seat's session (its row's session binding) and the
    /// rotation that seated it; a retirement's session, the entry it was the
    /// member of, why it ended and the rotation whose terminal step retired
    /// it. A retirement row that records none of them, as one written before
    /// them, reads them absent.
    ///
    /// RED (before the read maps them): every one of them reads absent.
    #[test]
    fn the_lifecycle_page_reads_the_facts_its_rows_record() {
        use crate::runtime::RotationTarget;
        let mob = MobId::from("lifecycle-mob");
        let identity = AgentIdentity::from("rotated");
        let retired_session = SessionId::new();
        let seated_session = SessionId::new();
        let rotation = RetiredRotation::new(
            RotationTarget::FreshSession,
            Generation::new(1),
            ProfileName::from("lead"),
        );
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(1),
            FenceToken::new(2),
            AgentRuntimeId::new(identity.clone(), Generation::new(1)),
            ProfileName::from("lead"),
        )
        .with_bridge_member_ref(Some(crate::event::MemberRef::from_bridge_session_id(
            seated_session.clone(),
        )));
        spawned.seat_rotation = Some(SeatRotation::successor(
            Generation::new(0),
            RotationTarget::FreshSession,
        ));
        let retired = |generation: u64, facts: crate::event::MemberRetiredFacts| {
            MobEventKind::MemberRetired {
                agent_identity: identity.clone(),
                generation: Generation::new(generation),
                role: ProfileName::from("worker"),
                session_archived: false,
                facts,
            }
        };
        let event = |cursor: u64, kind: MobEventKind| MobEvent {
            cursor,
            timestamp: chrono::Utc::now(),
            mob_id: mob.clone(),
            kind,
        };
        let events = [
            event(
                1,
                retired(
                    0,
                    crate::event::MemberRetiredFacts {
                        session_id: Some(retired_session.clone()),
                        cause: None,
                        identity_entry: Some(IdentityEntryOrigin::Declared),
                        unknown_identity_entry: None,
                        rotation: Some(rotation.clone()),
                        identity_ended: false,
                        jobs_not_ended: Some(vec!["job-a".to_string()]),
                    },
                ),
            ),
            event(2, MobEventKind::MemberSpawned(spawned)),
            event(3, retired(1, crate::event::MemberRetiredFacts::default())),
        ];
        let page = member_lifecycle_page(&mob, MobJournalCursor::START, &events);
        let facts = page
            .records
            .iter()
            .map(|record| record.event.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            facts,
            vec![
                MemberLifecycleEvent::Retired {
                    agent_identity: identity.clone(),
                    generation: Generation::new(0),
                    role: ProfileName::from("worker"),
                    session_id: Some(retired_session),
                    identity_entry: Some(IdentityEntryOrigin::Declared),
                    cause: None,
                    rotation: Some(rotation),
                    jobs_not_ended: Some(vec!["job-a".to_string()]),
                },
                MemberLifecycleEvent::Spawned {
                    agent_identity: identity.clone(),
                    generation: Generation::new(1),
                    role: ProfileName::from("lead"),
                    identity_entry: None,
                    history_unavailable: None,
                    session_id: Some(seated_session),
                    rotation: Some(SeatRotation::successor(
                        Generation::new(0),
                        RotationTarget::FreshSession,
                    )),
                },
                MemberLifecycleEvent::Retired {
                    agent_identity: identity.clone(),
                    generation: Generation::new(1),
                    role: ProfileName::from("worker"),
                    session_id: None,
                    identity_entry: None,
                    cause: None,
                    rotation: None,
                    jobs_not_ended: None,
                },
            ],
            "the read answers the facts each row records"
        );
    }

    /// The journal read answers a seat's session from its member ref, or,
    /// when the ref carries none (a placed member's: its ref is the host
    /// peer's), from the session the row records for it (`seat_session`,
    /// the session the seat's journal effect named).
    ///
    /// RED (before the read takes the recorded session): the placed seat
    /// reads no session.
    #[test]
    fn the_lifecycle_page_reads_a_placed_seats_session() {
        let mob = MobId::from("lifecycle-mob");
        let identity = AgentIdentity::from("placed");
        let session = SessionId::new();
        let spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::new(0),
            FenceToken::new(1),
            AgentRuntimeId::new(identity, Generation::new(0)),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(crate::event::MemberRef::BackendPeer {
            peer_id: "placed-peer".to_string(),
            address: "tcp://127.0.0.1:1".to_string(),
            pubkey: [7; 32],
            bootstrap_token: None,
            session_id: None,
        }))
        .with_seat_session(Some(session.clone()));
        let page = member_lifecycle_page(
            &mob,
            MobJournalCursor::START,
            &[MobEvent {
                cursor: 1,
                timestamp: chrono::Utc::now(),
                mob_id: mob.clone(),
                kind: MobEventKind::MemberSpawned(spawned),
            }],
        );
        let read = page.records.iter().find_map(|record| match &record.event {
            MemberLifecycleEvent::Spawned { session_id, .. } => Some(session_id.clone()),
            _ => None,
        });
        assert_eq!(
            read,
            Some(Some(session)),
            "the placed seat reads the session its row records"
        );
    }

    /// The plain terminal records the identity entry and the seal's cause
    /// only for the incarnation MobMachine binds the identity to before the
    /// step: the stale-runtime terminal arms end a retiring runtime whose
    /// identity is bound to a later incarnation and touch no entry state,
    /// so the row of such an end names neither the later incarnation's
    /// entry nor its mark. The session is the journal effect's either way.
    ///
    /// RED (before the facts check the binding): the stale end records the
    /// bound incarnation's entry and cause.
    #[test]
    fn a_stale_runtime_terminal_records_no_entry_or_cause() {
        let identity = AgentIdentity::from("rebound");
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&identity);
        let bound = AgentRuntimeId::new(identity.clone(), Generation::new(1));
        let mut state = mob_dsl::MobMachineState::default();
        state
            .identity_entry_origins
            .insert(dsl_identity.clone(), mob_dsl::IdentityEntryOrigin::Declared);
        state.identity_entry_retiring.insert(dsl_identity.clone());
        state
            .identity_to_runtime
            .insert(dsl_identity, mob_dsl::AgentRuntimeId::from_domain(&bound));
        let stale = plain_retirement_facts(
            &state,
            &identity,
            &AgentRuntimeId::new(identity.clone(), Generation::new(0)),
            None,
        )
        .expect("the stale end's facts");
        assert_eq!(
            (stale.identity_entry, stale.cause),
            (None, None),
            "a stale runtime's end names no entry and no cause"
        );
        let current = plain_retirement_facts(&state, &identity, &bound, None)
            .expect("the bound incarnation's facts");
        assert_eq!(
            (current.identity_entry, current.cause),
            (
                Some(IdentityEntryOrigin::Declared),
                Some(MemberRetirementCause::Unlisted)
            ),
            "the bound incarnation's end names both"
        );
    }
}
