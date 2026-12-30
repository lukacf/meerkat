//! The declared apply: a host's declarative roster of identity entries,
//! applied by MobMachine ([`super::MobHandle::apply_declared_roster`]).
//!
//! The host's data is the authority. Each declared identity gets one typed
//! verdict from MobMachine (`DeclareIdentityEntry`), decided from the
//! declaration and the machine's member facts, and the handle realizes it
//! with the mob's existing steps: a Dormant seat (on the entry's archived
//! session when it has one), a same-session restamp
//! ([`super::MobHandle::respawn_member`]), a rotation
//! ([`super::MobHandle::rotate_member`]) or the hold of an undeclared role
//! move (its wakes refused, a Live local member's run starts held until it
//! is released when idle). A complete roster is then sealed
//! (`SealDeclaredRoster`): every Declared entry it does not list is unlisted,
//! and its member is retired, the end of the retirement ending the entry.
//!
//! Each identity's answer is its own and typed: one identity's refusal or
//! failure never fails the pass. An unchanged roster writes nothing: no
//! journal row, no wake.
//!
//! A declaration carries its identity's member build as its host composed
//! it, or the identity's lifecycle facts only ([`DeclaredBuild`]). No member
//! is ever built from facts only: a verdict that would seat or rotate such
//! an identity's member takes no member step and answers
//! [`DeclaredEntryOutcome::BuildRequired`], and the host declares the
//! identity again with its composed build. A host whose builds are costly
//! to compose composes only the identities it expects the apply to seat or
//! rotate.
//!
//! The same verdicts realize a store-owned identity's update
//! ([`super::MobHandle::update_store_owned_identity`]): a declared apply of
//! that one identity under created custody, whose declaration step writes
//! the identity's row and the change's receipt. A partial roster carrying a
//! roster-owned identity's change ([`DeclaredRoster::with_change`]) writes
//! that change's receipt in its declaration step's transaction.

use std::collections::{BTreeMap, BTreeSet};

use meerkat_core::types::SessionId;

use crate::MobError;
use crate::ids::{AgentIdentity, Generation, ProfileName};
use crate::machines::mob_machine as mob_dsl;

use super::HistoryUnavailable;
use super::handle::SpawnMemberSpec;
use super::state::{MobCommand, ScopeAdmissionSubject};

/// The most declared identities one MobMachine step decides, and the most
/// seats one seat step commits: the dormant seat's chunk.
pub const DECLARED_APPLY_CHUNK: usize = super::dormant_seat::DORMANT_SEAT_CHUNK;

/// Test override of [`DECLARED_APPLY_CHUNK`], per mob, so a row crosses the
/// apply's chunk boundaries with a few identities: a debug build checks
/// every MobMachine invariant after each machine step, some of them
/// quadratic in the seated members, so a roster of hundreds of identities
/// takes many minutes there.
#[cfg(test)]
static DECLARED_APPLY_CHUNK_FOR_TEST: std::sync::Mutex<BTreeMap<crate::ids::MobId, usize>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Make the declared apply of `mob_id` take `size` identities per chunk.
#[cfg(test)]
pub(in crate::runtime) fn set_declared_apply_chunk_for_test(
    mob_id: &crate::ids::MobId,
    size: usize,
) {
    if let Ok(mut chunks) = DECLARED_APPLY_CHUNK_FOR_TEST.lock() {
        chunks.insert(mob_id.clone(), size);
    }
}

/// The size of every chunk of declarations the applies of a mob decided,
/// in order: the structural witness that an apply decides in chunks.
#[cfg(test)]
static DECLARED_APPLY_DECISIONS_FOR_TEST: std::sync::Mutex<
    BTreeMap<crate::ids::MobId, Vec<usize>>,
> = std::sync::Mutex::new(BTreeMap::new());

#[cfg(test)]
fn record_declared_apply_decision_for_test(mob_id: &crate::ids::MobId, declarations: usize) {
    if let Ok(mut decisions) = DECLARED_APPLY_DECISIONS_FOR_TEST.lock() {
        decisions
            .entry(mob_id.clone())
            .or_default()
            .push(declarations);
    }
}

/// Test read: the size of every chunk of declarations the applies of
/// `mob_id` decided, in order.
#[cfg(test)]
pub(in crate::runtime) fn declared_apply_decisions_for_test(
    mob_id: &crate::ids::MobId,
) -> Vec<usize> {
    DECLARED_APPLY_DECISIONS_FOR_TEST
        .lock()
        .ok()
        .and_then(|decisions| decisions.get(mob_id).cloned())
        .unwrap_or_default()
}

/// Every effect the copies of a mob's roster previews produced, in order:
/// the structural witness that a preview's machine steps name effects, all
/// of which are dropped with the copy.
#[cfg(test)]
static PREVIEW_DROPPED_EFFECTS_FOR_TEST: std::sync::Mutex<
    BTreeMap<crate::ids::MobId, Vec<mob_dsl::MobMachineEffect>>,
> = std::sync::Mutex::new(BTreeMap::new());

/// Record the effects one step of a roster preview of `mob_id` dropped.
#[cfg(test)]
pub(in crate::runtime) fn record_preview_dropped_effects_for_test(
    mob_id: &crate::ids::MobId,
    effects: &[mob_dsl::MobMachineEffect],
) {
    if let Ok(mut dropped) = PREVIEW_DROPPED_EFFECTS_FOR_TEST.lock() {
        dropped
            .entry(mob_id.clone())
            .or_default()
            .extend(effects.iter().cloned());
    }
}

/// Test read: every effect the roster previews of `mob_id` dropped so far,
/// in order.
#[cfg(test)]
pub(in crate::runtime) fn preview_dropped_effects_for_test(
    mob_id: &crate::ids::MobId,
) -> Vec<mob_dsl::MobMachineEffect> {
    PREVIEW_DROPPED_EFFECTS_FOR_TEST
        .lock()
        .ok()
        .and_then(|dropped| dropped.get(mob_id).cloned())
        .unwrap_or_default()
}

/// A host's declared roster ([`super::MobHandle::apply_declared_roster`]).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct DeclaredRoster {
    /// The identities the roster declares, each with its spec.
    pub entries: Vec<DeclaredEntry>,
    /// Whether the roster is the host's whole roster: a complete roster is
    /// sealed, and every Declared entry it does not list is unlisted (its
    /// member retired, the entry ended). An incomplete one declares its
    /// entries only (a registration, or an update of one identity).
    pub complete: bool,
    /// The role migrations the host declares, by identity: the role each
    /// identity's member may move from. A member whose role the roster
    /// changes without a declared migration from its current role is held,
    /// and so is an identity no member holds whose seat would resume a
    /// session last built under another role (its archived session, or its
    /// first-boot request's session) without a migration declared from that
    /// role. A migration for an identity the roster does not declare is
    /// ignored.
    pub role_migrations: BTreeMap<AgentIdentity, ProfileName>,
    /// The host's one-shot first-boot requests, by identity: the declared
    /// apply carries each out when it can (a seat on the request's session,
    /// a seated member that holds the identity already, or a fresh life) and
    /// names it in [`DeclaredRosterOutcome::first_boot_requests_carried_out`].
    /// The host consumes exactly those requests; any other stays the host's
    /// (a deferred, refused or failed answer keeps its request for the next
    /// apply, and the host's own creation carries out the request of an
    /// identity hosted on its first use or awaiting its held creation).
    pub first_boot_requests: BTreeMap<AgentIdentity, FirstBootRequest>,
    /// The roster-owned identity's change this partial apply carries out,
    /// when its host's roster writer wrote one
    /// ([`Self::with_change`]): the apply writes its receipt in its
    /// declaration step's transaction, a `Kept` answer included.
    pub change: Option<super::IdentityRosterChange>,
}

impl DeclaredRoster {
    /// The host's whole roster: unlisted entries are retired.
    #[must_use]
    pub fn complete(entries: impl IntoIterator<Item = DeclaredEntry>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            complete: true,
            ..Self::default()
        }
    }

    /// Part of the host's roster (a registration, an update): nothing is
    /// unlisted.
    #[must_use]
    pub fn partial(entries: impl IntoIterator<Item = DeclaredEntry>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            complete: false,
            ..Self::default()
        }
    }

    /// Declare that `identity`'s member may move from the role `from` to the
    /// role its declaration names.
    #[must_use]
    pub fn with_role_migration(
        mut self,
        identity: impl Into<AgentIdentity>,
        from: impl Into<ProfileName>,
    ) -> Self {
        self.role_migrations.insert(identity.into(), from.into());
        self
    }

    /// The roster-owned identity's change this apply carries out: its
    /// receipt is written with the apply's declaration step
    /// ([`DeclaredRosterOutcome::receipt`]), and a retry of the same
    /// operation answers that receipt.
    #[must_use]
    pub fn with_change(mut self, change: super::IdentityRosterChange) -> Self {
        self.change = Some(change);
        self
    }

    /// Carry out `identity`'s first-boot request.
    #[must_use]
    pub fn with_first_boot_request(
        mut self,
        identity: impl Into<AgentIdentity>,
        request: FirstBootRequest,
    ) -> Self {
        self.first_boot_requests.insert(identity.into(), request);
        self
    }
}

/// One declared identity.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DeclaredEntry {
    /// The identity's spec: its identity, role and runtime mode (lifecycle
    /// facts MobMachine records), its placement or binding (a placed or
    /// externally bound identity is hosted on its first use), and its
    /// descriptive facets and build inputs (labels, context, instructions),
    /// which are no lifecycle fact: a change of them alone is no new life
    /// and no restamp (a store-owned identity's label change excepted: its
    /// update restamps its member with its row's labels, see
    /// [`super::MobHandle::update_store_owned_identity`]; and the labels a
    /// roster-owned identity's declaration names are the declaration's
    /// wherever the apply seats its member or leaves it on its seat, see
    /// [`Self::declared_labels`]). The spec's launch mode is not read: the
    /// apply decides the session.
    pub spec: SpawnMemberSpec,
    /// Whether the host holds the identity's creation for its held protocol
    /// ([`super::MobHandle::spawn_held_until`]): an identity never created
    /// then awaits its held creation and is never seated otherwise. The
    /// host's current policy decides; nothing is kept of an earlier one.
    pub held_creation: bool,
    /// The host's preparation of the identity before its first seat, as its
    /// rule for the identity's profile derives it at this apply: an identity
    /// never seated whose preparation is `required` or `constructed` waits
    /// unseated for it ([`DeclaredEntryOutcome::PreparationPending`]). The
    /// host settles a `required` preparation by declaring the identity with
    /// none, and a `constructed` one by activating its held construction
    /// ([`super::MobHandle::settle_identity_preparation`]).
    pub preparation: crate::identity::IdentityPreparationMode,
    /// What the spec carries of the identity's member build: the build its
    /// host composed, or the identity's lifecycle facts only. No member is
    /// built from facts only ([`DeclaredBuild::FactsOnly`]).
    pub build: DeclaredBuild,
    /// The labels the host's declaration of a roster-owned identity names,
    /// as the host states them, whatever the declaration carries of the
    /// member build ([`Self::with_declared_labels`]). The declaration is
    /// the authority for the keys it names, at every step of the apply that
    /// seats the identity's member or leaves it on its seat:
    ///
    /// - A member the apply seats from the spec (an owed seat, a rotation, a
    ///   fresh life) is seated with them: they are set over the labels of
    ///   the build the spec carries, so a label the host's build step gave
    ///   another value reads as declared from the seat on.
    /// - A member the apply keeps ([`DeclaredEntryOutcome::Kept`]) takes
    ///   them on its roster entry: a key the entry lacks is added and a key
    ///   it holds under another value takes the declared one. Nothing else
    ///   changes: no seat row, no successor, nothing built or woken, and a
    ///   live member's own session keeps the labels it was built with until
    ///   its next build. The journal keeps the labels of the member's last
    ///   seat row, so every start's declaration is followed again.
    /// - A member the apply restamps ([`DeclaredEntryOutcome::Restamped`],
    ///   [`DeclaredEntryOutcome::RoleMigrated`]) takes them on its roster
    ///   entry in the same step, and its successor's seat row carries them.
    /// - A member whose step waits or is held takes them on its roster
    ///   entry all the same, since a label is no part of that step: a
    ///   restamp or a rotation that waits for its member's work
    ///   ([`DeclaredEntryOutcome::Deferred`]), and a role move the apply
    ///   holds because no migration is declared for it
    ///   ([`DeclaredEntryOutcome::RoleMigrationHeld`]).
    ///
    /// A member its host seats itself, outside the apply (an identity
    /// hosted on its first use, a successor the host respawns or rotates
    /// in), carries the labels of that spawn: the host states the declared
    /// ones on it with [`SpawnMemberSpec::seat_declared_labels`], and
    /// without that call the member takes them at the next apply that
    /// keeps it.
    ///
    /// Every other key of the member is left as its seat has it: a label
    /// only the host's build step sets, and a label the declaration stops
    /// naming. A restamp carries such a label over, and it goes when the
    /// member is seated again from a spec. `None` declares nothing about
    /// labels; a candidate composition follows none; and a store-owned
    /// identity's labels are its row's.
    pub declared_labels: Option<BTreeMap<String, String>>,
}

impl DeclaredEntry {
    /// A declared identity, created by the apply when it is not held and
    /// needs no preparation.
    #[must_use]
    pub fn new(spec: SpawnMemberSpec) -> Self {
        Self {
            spec,
            held_creation: false,
            preparation: crate::identity::IdentityPreparationMode::None,
            build: DeclaredBuild::Composed,
            declared_labels: None,
        }
    }

    /// The labels the host's declaration names for the identity
    /// ([`Self::declared_labels`]).
    #[must_use]
    pub fn with_declared_labels(mut self, labels: BTreeMap<String, String>) -> Self {
        self.declared_labels = Some(labels);
        self
    }

    /// What the labels a declaration names do where the apply collects its
    /// entries ([`Self::declared_labels`]).
    ///
    /// A declaration under created custody states none, whatever its host
    /// wrote: a store-owned identity's labels are its row's, so they are
    /// dropped here, before a seat or a kept member could take them. This
    /// is the one place that custody is asked about them.
    ///
    /// A roster-owned identity's are set over the labels of the member
    /// build its spec carries, by the one seat rule
    /// ([`SpawnMemberSpec::seat_declared_labels`]): every member the apply
    /// builds from the spec is then seated with them. A declaration of
    /// lifecycle facts only builds no member; its labels go on to the
    /// declaration step, which sets them on a member it leaves on its seat.
    fn seat_declared_labels(&mut self) {
        if self.spec.created_custody {
            self.declared_labels = None;
            return;
        }
        if !self.build.carries_member_build() {
            return;
        }
        if let Some(named) = self.declared_labels.as_ref() {
            self.spec.seat_declared_labels(named);
        }
    }

    /// What the spec carries of the identity's member build
    /// ([`Self::build`]).
    #[must_use]
    pub fn with_build(mut self, build: DeclaredBuild) -> Self {
        self.build = build;
        self
    }

    /// The host's preparation of the identity before its first seat
    /// ([`Self::preparation`]).
    #[must_use]
    pub fn with_preparation(
        mut self,
        preparation: crate::identity::IdentityPreparationMode,
    ) -> Self {
        self.preparation = preparation;
        self
    }

    /// Whether the host holds the identity's creation for its held protocol.
    #[must_use]
    pub fn with_held_creation(mut self, held_creation: bool) -> Self {
        self.held_creation = held_creation;
        self
    }
}

/// What a declaration carries of its identity's member build
/// ([`DeclaredEntry::build`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclaredBuild {
    /// The spec is the identity's member build as its host composed it: a
    /// verdict that seats, rotates or migrates the identity's member builds
    /// the member from it (a role migration's successor builds with the
    /// spec's build inputs on the kept session).
    #[default]
    Composed,
    /// The spec carries the identity's lifecycle facts (its identity, role,
    /// runtime mode, and placement or binding) and none of its member build.
    /// A verdict that would seat, rotate or migrate its member (an owed
    /// seat, a rotation onto a fresh session, a role migration on the
    /// member's own session, a first-boot `Fresh` request's fresh life)
    /// takes no member step and answers
    /// [`DeclaredEntryOutcome::BuildRequired`]. Every other verdict answers
    /// as for a composed declaration, since it builds nothing from the spec:
    /// a kept member, a runtime-mode restamp on the member's own session
    /// (which keeps the build inputs its session's builds recorded), a hold,
    /// a refusal.
    FactsOnly,
}

impl DeclaredBuild {
    /// Whether the declaration carries the identity's member build, so a
    /// verdict may build the member from its spec. Every kind answers here,
    /// so a kind added later builds no member until it does.
    fn carries_member_build(self) -> bool {
        match self {
            Self::Composed => true,
            Self::FactsOnly => false,
        }
    }
}

/// A host's one-shot first-boot request for one identity
/// ([`DeclaredRoster::first_boot_requests`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FirstBootRequest {
    /// Seat the identity on this session, its committed session. An
    /// identity whose member is seated already settles the request.
    Resume { session_id: SessionId },
    /// Start the identity's fresh life on a new session: a seated member is
    /// rotated onto one, and an unseated identity is seated on one (its
    /// archived session is let go).
    Fresh,
}

/// Why the declared apply refused one identity
/// ([`DeclaredEntryOutcome::Refused`]). Nothing of it was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclaredEntryRefusal {
    /// A worker member holds the name.
    NameHeldByWorker,
    /// The identity store manages the identity through an intent row (a
    /// host adoption): the declared apply does not drive it.
    HostAdopted,
    /// This composition of the mob is not authoritative (a candidate): it
    /// declares nothing. `would_be` is the verdict an authoritative
    /// composition would give the same declaration over the same state,
    /// decided by MobMachine's one verdict rule: it is reported and never
    /// applied.
    NonAuthoritative { would_be: DeclaredEntryVerdict },
    /// The roster declares the identity more than once.
    DuplicateDeclaration,
    /// The roster carries a first-boot request for an identity it does not
    /// declare.
    UndeclaredFirstBootRequest,
    /// The name is a removed created entry's
    /// ([`super::IdentityEntryRead::Removed`]): it is never an entry or a
    /// member again.
    NameTombstoned,
    /// The name's entry is one this build cannot read
    /// ([`super::IdentityEntryRead::Unreadable`]): nothing acts on it.
    NameUnreadable,
}

/// The verdict an authoritative composition of the mob would give one
/// declaration ([`DeclaredEntryRefusal::NonAuthoritative`]'s `would_be`): what
/// its declared apply would do with the identity over the same state. A
/// candidate composition reports it and applies nothing. The vocabulary is
/// closed, so a host's projection of it matches every verdict: a new verdict
/// is a breaking change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredEntryVerdict {
    /// The identity's member keeps its seat ([`DeclaredEntryOutcome::Kept`]),
    /// or starts its fresh life when a first-boot `Fresh` request names it.
    Kept,
    /// The identity is owed its seat: it is seated Dormant, on a first-boot
    /// request's session, its archived session or a fresh one
    /// ([`DeclaredEntryOutcome::Seated`]).
    SeatOwed,
    /// The identity is hosted on its first use
    /// ([`DeclaredEntryOutcome::HostedOnFirstUse`]).
    HostedOnFirstUse,
    /// The identity awaits its held creation
    /// ([`DeclaredEntryOutcome::AwaitingHeldCreation`]).
    AwaitHeldCreation,
    /// The identity, never seated, awaits its host's preparation
    /// ([`DeclaredEntryOutcome::PreparationPending`]).
    PreparationPending,
    /// The member is restamped with its declared runtime mode on its own
    /// session ([`DeclaredEntryOutcome::Restamped`]).
    RuntimeModeRestamp,
    /// The member is restamped under its declared role on its own session
    /// ([`DeclaredEntryOutcome::RoleMigrated`]).
    RoleMigrate,
    /// The member moves to a fresh session under its declared role
    /// ([`DeclaredEntryOutcome::RoleRotated`]).
    RoleRotate,
    /// The member's role move is held: the roster declares no migration from
    /// its role ([`DeclaredEntryOutcome::RoleMigrationHeld`]).
    RoleMigrationHeld,
    /// The member's spawn, wake, retirement, removal or archive, or the
    /// identity's held construction, is in flight: the apply leaves it to
    /// the next one ([`DeclaredEntryOutcome::Deferred`]).
    LifecycleInFlight,
    /// A worker member holds the name
    /// ([`DeclaredEntryRefusal::NameHeldByWorker`]).
    NameHeldByWorker,
    /// The identity store manages the identity
    /// ([`DeclaredEntryRefusal::HostAdopted`]).
    HostAdopted,
    /// A store-owned update of an archived identity, or of one awaiting its
    /// host's preparation: its row is the whole change.
    RecordOnly,
}

impl DeclaredEntryVerdict {
    /// The public form of MobMachine's verdict for a declaration an
    /// authoritative composition decided; `None` for a verdict only a
    /// candidate composition, a stopped mob or a reserved name answers.
    fn of_authoritative(verdict: mob_dsl::IdentityEntryVerdict) -> Option<Self> {
        Some(match verdict {
            mob_dsl::IdentityEntryVerdict::Kept => Self::Kept,
            mob_dsl::IdentityEntryVerdict::SeatOwed => Self::SeatOwed,
            mob_dsl::IdentityEntryVerdict::HostedOnFirstUse => Self::HostedOnFirstUse,
            mob_dsl::IdentityEntryVerdict::AwaitHeldCreation => Self::AwaitHeldCreation,
            mob_dsl::IdentityEntryVerdict::PreparationPending => Self::PreparationPending,
            mob_dsl::IdentityEntryVerdict::RuntimeModeRestamp => Self::RuntimeModeRestamp,
            mob_dsl::IdentityEntryVerdict::RoleMigrate => Self::RoleMigrate,
            mob_dsl::IdentityEntryVerdict::RoleRotate => Self::RoleRotate,
            mob_dsl::IdentityEntryVerdict::RoleMigrationHeld => Self::RoleMigrationHeld,
            mob_dsl::IdentityEntryVerdict::LifecycleInFlight => Self::LifecycleInFlight,
            mob_dsl::IdentityEntryVerdict::RefusedNameHeldByWorker => Self::NameHeldByWorker,
            mob_dsl::IdentityEntryVerdict::RefusedHostAdopted => Self::HostAdopted,
            mob_dsl::IdentityEntryVerdict::RecordOnly => Self::RecordOnly,
            mob_dsl::IdentityEntryVerdict::RefusedNonAuthoritative
            | mob_dsl::IdentityEntryVerdict::MobNotRunning
            | mob_dsl::IdentityEntryVerdict::RefusedNameOwnedByCreated
            | mob_dsl::IdentityEntryVerdict::RefusedNameTombstoned
            | mob_dsl::IdentityEntryVerdict::RefusedNameUnreadable => return None,
        })
    }
}

/// The declared apply's answer for one identity.
#[derive(Debug)]
#[non_exhaustive]
pub enum DeclaredEntryOutcome {
    /// Seated Dormant on `session_id`: its archived session (the identity
    /// comes back with its history), a first-boot request's session, or a
    /// fresh one. `history_unavailable` is set when the identity's archived
    /// session is gone from the store and the identity was seated on a
    /// fresh session.
    Seated {
        session_id: SessionId,
        history_unavailable: Option<HistoryUnavailable>,
    },
    /// A fresh spec that owes a kickoff was spawned, live, on `session_id`.
    /// `history_unavailable` is set when the identity's archived session is
    /// gone from the store and the identity was embodied on a fresh session.
    Embodied {
        session_id: SessionId,
        history_unavailable: Option<HistoryUnavailable>,
    },
    /// The identity's member keeps its seat: nothing was written. A change
    /// of descriptive facets alone answers this (the labels a roster-owned
    /// declaration states are set on the member's roster entry,
    /// [`DeclaredEntry::declared_labels`]), and so does a change of
    /// placement alone (placement is read only for an identity no member
    /// holds). A store-owned identity's label change answers this too: no
    /// successor is seated for a label, and its idle member is released so
    /// that its next build takes the row's labels.
    Kept,
    /// The member was restamped on its own session, at `generation`, with
    /// its declared runtime mode (a store-owned identity's member with its
    /// row's labels too).
    Restamped { generation: Generation },
    /// The member was restamped under its declared new role on its own
    /// session, at `generation`.
    RoleMigrated { generation: Generation },
    /// The member moved to a fresh session, `session_id`, under its declared
    /// role and runtime mode: its session lives in memory only.
    RoleRotated { session_id: SessionId },
    /// The identity's first-boot request started its fresh life on
    /// `session_id`.
    FreshLife { session_id: SessionId },
    /// The roster moves the member from role `from` to role `to` without a
    /// declared migration: the member is held until an apply declares the
    /// move or restores the role. Every wake of it is refused, and a Live
    /// local member starts no new run (its run starts are held,
    /// [`crate::HostRunStartHoldReason::HostPreparation`]): its run in
    /// flight finishes, and it is released when idle. A placed member's runs
    /// start on its member host, which this mob's run-start holds do not
    /// reach: a Live placed member keeps serving under its previous role
    /// until an apply ends the hold. The hold ends in the
    /// step that commits the declared role (the restamp or rotation of a
    /// later apply), not at that apply's verdict. An identity no member holds
    /// whose seat would resume a session last built under `from` is not
    /// seated until then.
    RoleMigrationHeld { from: ProfileName, to: ProfileName },
    /// The identity awaits its held creation.
    AwaitingHeldCreation,
    /// The identity, never seated, awaits its host's preparation: it is not
    /// seated, and a delivery to it is refused retryable until the host
    /// settles it ([`DeclaredEntry::preparation`]).
    PreparationPending,
    /// The identity is hosted on its first use: its host creates the member
    /// (a spawn whose spec carries entry custody).
    HostedOnFirstUse,
    /// Left to the next apply, for a cause that clears on its own (a member
    /// that is busy, or whose spawn, wake or retirement is in flight, or a
    /// store that cannot serve now): nothing of it was done. A store-owned
    /// identity's label restamp left this way stays owed, recorded in its
    /// row, to the update's retry or the identity's next update once the
    /// member is idle; meanwhile the member's roster entry reads its row's
    /// labels and its builds are compared with them
    /// ([`super::MobHandle::update_store_owned_identity`]).
    Deferred { reason: MobError },
    /// Refused, typed: nothing of it was written.
    Refused { refusal: DeclaredEntryRefusal },
    /// Left as it is, for a typed note: a quiet steady state, not a refusal,
    /// that no apply retries and that retires nothing.
    Noted { note: DeclaredEntryNote },
    /// Realizing the identity's verdict failed, typed: an apply runs it
    /// again only once the cause is fixed.
    Failed { error: MobError },
    /// The identity's verdict seats, rotates or migrates its member, and its
    /// declaration carried the identity's lifecycle facts only
    /// ([`DeclaredBuild::FactsOnly`]): no member step was taken, so a
    /// first-boot request that the seat or the fresh life would carry out is
    /// not carried out. Its declaration was decided as any other's. The host
    /// declares the identity again with its composed build.
    BuildRequired,
}

/// Why the declared apply left a listed identity as it is
/// ([`DeclaredEntryOutcome::Noted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclaredEntryNote {
    /// The identity is store-owned (its record is its row in the identity
    /// store, for example after its adoption): the roster's listing of it
    /// changes nothing, and a roster that keeps listing it (a rollback to a
    /// roster generation from before the adoption included) retires nothing.
    OwnedByStore,
}

/// What the seal did with one Declared entry the complete roster does not
/// list, or the apply with one unlisted legacy member
/// ([`DeclaredRosterOutcome::unlisted`]).
#[derive(Debug)]
#[non_exhaustive]
pub enum UnlistedEntryOutcome {
    /// Its member was retired (the journal records the cause
    /// [`super::MemberRetirementCause::Unlisted`]), and the end of the
    /// retirement ended the entry. An unlisted legacy member placed on a
    /// member host, or bound to no session, is retired at its incarnation
    /// through the ordinary retirement without becoming an entry: its
    /// retirement records no cause, and its name is left free (no entry, no
    /// tombstone).
    Retired,
    /// No member held it: the entry was removed at once.
    Removed,
    /// Its member's retirement failed: the entry stays marked, and the next
    /// complete apply retires it again. For a legacy member the complete
    /// roster does not list, its adoption or its retirement failed: it stays
    /// a member, no entry, and the next complete apply decides it again.
    Failed { error: MobError },
    /// An unlisted legacy member (both marks, no host's intent row) that
    /// MobMachine neither adopted nor retired, for `reason`. It stays as it
    /// is, and the next complete apply decides it again.
    NotAdopted { reason: NotAdoptedReason },
}

/// Why MobMachine neither adopted nor retired an unlisted legacy member
/// ([`UnlistedEntryOutcome::NotAdopted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotAdoptedReason {
    /// The member's retirement started already, and its end ends the
    /// member.
    Retiring,
}

/// The answer of [`super::MobHandle::apply_declared_roster`].
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct DeclaredRosterOutcome {
    /// Every declared identity's answer, and every identity a first-boot
    /// request names.
    pub entries: BTreeMap<AgentIdentity, DeclaredEntryOutcome>,
    /// What a complete roster's seal did with each Declared entry it does
    /// not list, but one whose spawn is still in flight, which a later seal
    /// unlists.
    pub unlisted: BTreeMap<AgentIdentity, UnlistedEntryOutcome>,
    /// The identities whose first-boot request this apply carried out: the
    /// host consumes exactly these requests
    /// ([`DeclaredRoster::first_boot_requests`]).
    pub first_boot_requests_carried_out: BTreeSet<AgentIdentity>,
    /// The receipt of the change the apply carried out
    /// ([`DeclaredRoster::with_change`]), committed with its declaration
    /// step or before.
    pub receipt: Option<crate::identity::IdentityChangeReceipt>,
}

/// What a declared apply of a roster would decide for each identity the
/// roster declares, read without applying it
/// ([`super::MobHandle::preview_declared_roster`]).
///
/// A preview is no decision. Nothing was declared, seated, moved, unlisted,
/// journaled or woken for it, and no apply of the mob was opened. An apply
/// made later decides again, on the state it finds then: a preview binds
/// neither that apply nor a start of the mob.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct DeclaredRosterPreview {
    /// Every declared identity's preview, and every identity a first-boot
    /// request names.
    pub entries: BTreeMap<AgentIdentity, DeclaredEntryPreview>,
    /// The session each declared identity no member holds would be seated
    /// on by resuming it, with the role that session was last built under:
    /// the observation the apply decides such an identity over. It is the
    /// session an owed seat resumes ([`DeclaredEntryVerdict::SeatOwed`]) and
    /// the one a held role move keeps the identity off
    /// ([`DeclaredEntryVerdict::RoleMigrationHeld`]). An identity a member
    /// holds, one whose first-boot request is `Fresh`, and one with no
    /// session to resume have none: an owed seat of theirs is a fresh one.
    pub resumes: BTreeMap<AgentIdentity, DeclaredResume>,
    /// Whether the mob read Stopped when the preview was decided. The
    /// verdicts are then the ones MobMachine gives the declarations once
    /// the mob is resumed: they were decided on a copy of its state that
    /// took the machine's own resume, and the mob itself stayed stopped.
    /// `false` for a running mob, whose declarations were decided over its
    /// state as it is.
    pub decided_as_resumed: bool,
}

/// The session a declared identity no member holds would be seated on by
/// resuming it, as a roster preview observed it
/// ([`DeclaredRosterPreview::resumes`]): its first-boot `Resume` request's
/// session or, with no request, on a service that keeps durable sessions,
/// the archived session MobMachine records for it.
///
/// It is what the apply observes before it decides, not a promise of the
/// seat: a seat whose session is gone from the store by then is seated on a
/// fresh one, with the notice ([`DeclaredEntryOutcome::Seated`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeclaredResume {
    /// The session.
    pub session_id: SessionId,
    /// The role the session was last built under, as its owner records it.
    /// `None` for a session no build created, and for one that records no
    /// role.
    pub last_built_under: Option<ProfileName>,
}

/// One identity's answer of a roster preview ([`DeclaredRosterPreview`]).
#[derive(Debug)]
#[non_exhaustive]
pub enum DeclaredEntryPreview {
    /// The verdict the apply of an authoritative composition gives the
    /// declaration over the mob's state as it is stored now, decided by
    /// MobMachine's one verdict rule. A candidate composition answers the
    /// same verdict: the one its own apply reports it would be
    /// ([`DeclaredEntryRefusal::NonAuthoritative`]).
    Verdict(DeclaredEntryVerdict),
    /// The apply would refuse the identity for a cause no verdict names: a
    /// duplicate declaration, a first-boot request for an identity the
    /// roster does not declare, a removed name or a name whose entry this
    /// build cannot read.
    Refused(DeclaredEntryRefusal),
    /// The apply would leave the identity as it is, for a typed note
    /// ([`DeclaredEntryOutcome::Noted`]).
    Noted(DeclaredEntryNote),
    /// The declaration could not be decided: an observation it is decided
    /// by could not be read now, its role does not resolve in the mob's
    /// definition, or its member's incarnation moved while it was
    /// observed. The apply answers such an identity deferred or failed.
    Undecided(MobError),
}

/// One declaration MobMachine decides (`DeclareIdentityEntry`), with the
/// shell's raw observations. A spec that names no runtime mode declares its
/// role's, which the actor resolves.
#[derive(Debug, Clone)]
pub(in crate::runtime) struct IdentityDeclaration {
    pub(in crate::runtime) agent_identity: AgentIdentity,
    pub(in crate::runtime) profile_name: ProfileName,
    pub(in crate::runtime) runtime_mode: Option<crate::MobRuntimeMode>,
    pub(in crate::runtime) placement: mob_dsl::EntryPlacementKind,
    pub(in crate::runtime) held_creation: bool,
    pub(in crate::runtime) declared_migration_from: Option<ProfileName>,
    pub(in crate::runtime) intent_managed: bool,
    pub(in crate::runtime) session_memory_only: bool,
    /// The role the session an unseated identity's seat would resume was
    /// last built under, as its owner records it: the identity's archived
    /// session, or its first-boot request's session. `None` for a seated
    /// identity, a fresh seat, a session no build created, or one that
    /// records no role.
    pub(in crate::runtime) resume_session_role: Option<ProfileName>,
    /// The kind of the host's first-boot request for the identity, if the
    /// roster carries one: the declaration's step ends the first-boot
    /// preparation the request carries out.
    pub(in crate::runtime) first_boot: mob_dsl::FirstBootRequestKind,
    /// Whose declaration it is: a store-owned identity's update (its
    /// Created entry), or a host's roster (a Declared entry or a free name).
    pub(in crate::runtime) created_custody: bool,
    /// Whether the host's rule requires the identity's preparation before
    /// its first seat ([`DeclaredEntry::preparation`]): a roster's
    /// declaration only, never a store-owned identity's.
    pub(in crate::runtime) preparation_required: bool,
    /// The listed legacy member's observation the declared apply's
    /// adoption decided on: the generation of the member's incarnation and
    /// the legacy marks on its spawn row. `None` when the apply offered no
    /// adoption (no member holds the identity, it is an entry already, the
    /// identity store manages it, or a store-owned update declares it),
    /// which declares neither mark. MobMachine reads it only in a candidate
    /// composition, whose adoption adopts nothing: it decides the verdict
    /// an authoritative composition would give on the basis that
    /// composition's adoption of the member gives.
    pub(in crate::runtime) legacy: Option<super::identity_entry::ObservedLegacyMember>,
    /// The labels the host's declaration names
    /// ([`DeclaredEntry::declared_labels`]). No machine input carries them
    /// and no verdict reads them: the step that decided the declaration
    /// follows them on the roster entry of a roster-owned identity it kept.
    pub(in crate::runtime) declared_labels: Option<BTreeMap<String, String>>,
}

impl IdentityDeclaration {
    /// The declaration's machine input, with its resolved runtime mode.
    pub(in crate::runtime) fn machine_input(
        &self,
        runtime_mode: crate::MobRuntimeMode,
    ) -> mob_dsl::MobMachineInput {
        // No observation declares neither mark: MobMachine adopts no member
        // on it, whatever the generation.
        let legacy = self
            .legacy
            .unwrap_or(super::identity_entry::ObservedLegacyMember {
                generation: crate::ids::Generation::INITIAL,
                marks: super::identity_entry::LegacyRosterMarks::default(),
            });
        mob_dsl::MobMachineInput::DeclareIdentityEntry {
            agent_identity: mob_dsl::AgentIdentity::from_domain(&self.agent_identity),
            profile_name: self.profile_name.as_str().to_string(),
            runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::from(runtime_mode),
            placement: self.placement,
            held_creation: self.held_creation,
            declared_migration_from: self
                .declared_migration_from
                .as_ref()
                .map(|profile| profile.as_str().to_string()),
            intent_managed: self.intent_managed,
            session_memory_only: self.session_memory_only,
            resume_session_role: self
                .resume_session_role
                .as_ref()
                .map(|profile| profile.as_str().to_string()),
            first_boot: self.first_boot,
            created_custody: self.created_custody,
            preparation_required: self.preparation_required,
            legacy_marker: legacy.marks.durable_identity,
            legacy_label: legacy.marks.own_identity_label,
            legacy_generation: mob_dsl::Generation::from_domain(legacy.generation),
        }
    }
}

/// The raw observations the declarations of one roster are decided by, as
/// the shell read them once for the pass: an apply's, or a preview's. Both
/// build each identity's declaration from them here, so a preview is decided
/// on what the apply would declare.
struct DeclarationObservations<'a> {
    /// The role migrations the roster declares, by identity.
    role_migrations: &'a BTreeMap<AgentIdentity, ProfileName>,
    /// The roster's first-boot requests, by identity.
    first_boot_requests: &'a BTreeMap<AgentIdentity, FirstBootRequest>,
    /// The declared identities the identity store manages.
    intent_managed: &'a BTreeSet<AgentIdentity>,
    /// Whether the session service keeps no durable member session.
    session_memory_only: bool,
    /// The role the session each unseated identity's seat would resume was
    /// last built under.
    resume_session_roles: &'a BTreeMap<AgentIdentity, ProfileName>,
    /// The legacy adoption's observation of each listed legacy member.
    legacy_observed: &'a BTreeMap<AgentIdentity, super::identity_entry::ObservedLegacyMember>,
}

impl DeclarationObservations<'_> {
    /// `entry`'s declaration, with the observations of its identity.
    fn declaration_of(&self, entry: &DeclaredEntry) -> IdentityDeclaration {
        let identity = &entry.spec.identity;
        IdentityDeclaration {
            agent_identity: identity.clone(),
            profile_name: entry.spec.role_name.clone(),
            runtime_mode: entry.spec.runtime_mode,
            placement: placement_kind(&entry.spec),
            held_creation: entry.held_creation,
            declared_migration_from: self.role_migrations.get(identity).cloned(),
            intent_managed: self.intent_managed.contains(identity),
            session_memory_only: self.session_memory_only,
            resume_session_role: self.resume_session_roles.get(identity).cloned(),
            first_boot: match self.first_boot_requests.get(identity) {
                None => mob_dsl::FirstBootRequestKind::None,
                Some(FirstBootRequest::Resume { .. }) => mob_dsl::FirstBootRequestKind::Resume,
                Some(FirstBootRequest::Fresh) => mob_dsl::FirstBootRequestKind::Fresh,
            },
            created_custody: entry.spec.created_custody,
            preparation_required: !entry.spec.created_custody
                && super::identity_preparation::preparation_required(entry.preparation),
            legacy: self.legacy_observed.get(identity).copied(),
            declared_labels: entry.declared_labels.clone(),
        }
    }
}

impl DeclaredEntryPreview {
    /// The preview of `identity` for MobMachine's verdict `verdict`, which a
    /// preview's copy of the machine decided as an authoritative
    /// composition does. A name the apply answers with a note or a refusal
    /// no verdict names is answered as the apply answers it.
    fn of_machine(identity: &AgentIdentity, verdict: mob_dsl::IdentityEntryVerdict) -> Self {
        match verdict {
            mob_dsl::IdentityEntryVerdict::RefusedNameOwnedByCreated => {
                Self::Noted(DeclaredEntryNote::OwnedByStore)
            }
            mob_dsl::IdentityEntryVerdict::RefusedNameTombstoned => {
                Self::Refused(DeclaredEntryRefusal::NameTombstoned)
            }
            mob_dsl::IdentityEntryVerdict::RefusedNameUnreadable => {
                Self::Refused(DeclaredEntryRefusal::NameUnreadable)
            }
            verdict => match DeclaredEntryVerdict::of_authoritative(verdict) {
                Some(verdict) => Self::Verdict(verdict),
                // A candidate's own refusal is answered with the verdict it
                // reports, and the copy a preview decides on runs: neither
                // reaches here.
                None => Self::Undecided(MobError::Internal(format!(
                    "MobMachine answered the preview of '{identity}' with {verdict:?}"
                ))),
            },
        }
    }
}

/// MobMachine's verdict for one declaration, with the runtime mode it was
/// declared with and the identity's archived session record after the step;
/// or the typed reason it was not decided.
pub(in crate::runtime) struct DeclarationVerdict {
    pub(in crate::runtime) agent_identity: AgentIdentity,
    pub(in crate::runtime) verdict: Result<DecidedDeclaration, MobError>,
}

/// One declaration step's answer: each declaration's verdict, and what the
/// step answered of the change it carried.
pub(in crate::runtime) struct DeclarationStep {
    pub(in crate::runtime) verdicts: Vec<DeclarationVerdict>,
    pub(in crate::runtime) change: Option<super::identity_change::DeclaredChangeAnswer>,
}

/// One decided declaration ([`DeclarationVerdict`]). `would_be` is the
/// verdict MobMachine's candidate refusal reports an authoritative
/// composition would give ([`DeclaredEntryRefusal::NonAuthoritative`]).
pub(in crate::runtime) struct DecidedDeclaration {
    /// A committed build edit hands its release to the actor before the
    /// caller can disappear. This receiver conveys its first result only.
    pub(in crate::runtime) build_release:
        Option<crate::tokio::sync::oneshot::Receiver<Result<(), MobError>>>,
    pub(in crate::runtime) verdict: mob_dsl::IdentityEntryVerdict,
    pub(in crate::runtime) runtime_mode: crate::MobRuntimeMode,
    pub(in crate::runtime) archived_session: Option<SessionId>,
    pub(in crate::runtime) would_be: Option<mob_dsl::IdentityEntryVerdict>,
}

/// The seal's answer: its verdict, the Declared entries it marked (their
/// members are retired) and the ones it removed at once.
pub(in crate::runtime) struct SealAnswer {
    pub(in crate::runtime) verdict: mob_dsl::DeclaredRosterSealVerdict,
    pub(in crate::runtime) marked: Vec<AgentIdentity>,
    pub(in crate::runtime) removed: Vec<AgentIdentity>,
}

/// One declaration a roster preview decides
/// ([`super::MobHandle::preview_declared_roster`]).
#[derive(Debug, Clone)]
pub(in crate::runtime) struct PreviewedDeclaration {
    pub(in crate::runtime) declaration: IdentityDeclaration,
    /// For a listed legacy member the roster's apply would offer
    /// MobMachine's adoption first (the declaration carries its
    /// observation, [`IdentityDeclaration::legacy`]): whether a host's
    /// identity intent row names the member, readable or not, as the
    /// history the preview read records it. Not read for any other
    /// declaration.
    pub(in crate::runtime) legacy_intent_row: bool,
}

/// One previewed declaration's verdict: MobMachine's verdict for it as an
/// authoritative composition decides it, or the typed reason it was not
/// decided.
pub(in crate::runtime) struct PreviewedVerdict {
    pub(in crate::runtime) agent_identity: AgentIdentity,
    pub(in crate::runtime) verdict: Result<mob_dsl::IdentityEntryVerdict, MobError>,
}

/// A roster preview's answer from the actor: each declaration's verdict,
/// and whether they were decided as after the mob's resume
/// ([`DeclaredRosterPreview::decided_as_resumed`]).
pub(in crate::runtime) struct DeclarationPreview {
    pub(in crate::runtime) verdicts: Vec<PreviewedVerdict>,
    pub(in crate::runtime) decided_as_resumed: bool,
}

/// Where a declared spec's member lives: a placed member or one bound to an
/// external backend is hosted on its first use, any other is local.
pub(super) fn placement_kind(spec: &SpawnMemberSpec) -> mob_dsl::EntryPlacementKind {
    match (&spec.placement, &spec.binding) {
        (Some(_), _) | (None, Some(crate::RuntimeBinding::HostMaterialized { .. })) => {
            mob_dsl::EntryPlacementKind::Placed
        }
        (None, Some(crate::RuntimeBinding::External { .. })) => {
            mob_dsl::EntryPlacementKind::External
        }
        (None, Some(crate::RuntimeBinding::Session) | None) => mob_dsl::EntryPlacementKind::Local,
    }
}

/// Whether a failure clears on its own: the identity is deferred to the next
/// apply rather than failed.
fn apply_error_is_retryable(error: &MobError) -> bool {
    super::builder::restore_error_is_retryable(error)
}

/// The declared identities the identity store manages: a host-adopted
/// intent row in `history`, readable or not, names them. A created entry's
/// row is not one: MobMachine refuses a created name itself. A mob without an
/// identity store has none.
fn declared_apply_intent_managed(
    history: Option<&super::MemberBindingHistory>,
    declared: &BTreeMap<AgentIdentity, DeclaredEntry>,
) -> BTreeSet<AgentIdentity> {
    let Some(history) = history else {
        return BTreeSet::new();
    };
    declared
        .keys()
        .filter(|identity| {
            matches!(
                history.identity_management(identity),
                super::MemberIdentityManagement::IntentManaged
                    | super::MemberIdentityManagement::IntentUnreadable
            )
        })
        .cloned()
        .collect()
}

/// The legacy adoption's observation of the listed member `identity`, for a
/// roster preview: the generation and the legacy marks of the member's
/// current incarnation, and whether a host's identity intent row names it,
/// read from `history` alone (the one read the preview made). Nothing is
/// sent to the actor and nothing is adopted. A mob without an identity store
/// has no history to observe the member in, as the apply's adoption has no
/// store to adopt it in; a member the history does not record yet is
/// answered retryable.
fn observed_listed_legacy_member(
    history: Option<&super::MemberBindingHistory>,
    identity: &AgentIdentity,
) -> Result<(super::identity_entry::ObservedLegacyMember, bool), MobError> {
    let history =
        history.ok_or(crate::store::MobStoreError::IdentityMemberAtomicPersistenceUnavailable)?;
    let binding =
        history
            .last_binding(identity)
            .ok_or_else(|| MobError::LifecycleOperationPending {
                intent: format!(
                    "preview the declaration of '{identity}', whose seat the member history \
                     does not record yet"
                ),
            })?;
    let observation = super::identity_entry::LegacyMemberObservation::of(binding, true);
    Ok((
        super::identity_entry::ObservedLegacyMember {
            generation: binding.generation(),
            marks: observation.marks,
        },
        observation.intent_row,
    ))
}

/// A declared identity's answer for an error of its realization.
fn failure_outcome(error: MobError) -> DeclaredEntryOutcome {
    if apply_error_is_retryable(&error) {
        DeclaredEntryOutcome::Deferred { reason: error }
    } else {
        DeclaredEntryOutcome::Failed { error }
    }
}

/// MobMachine's answer to the opening of a declared apply
/// (`OpenDeclaredApply`).
pub(in crate::runtime) enum DeclaredApplyOpening {
    /// The apply is open, under the lease of its open fact.
    Opened(DeclaredApplyLease),
    /// Another apply of the mob is open: refused, retryable.
    Busy,
}

/// The lease of an open declared apply's fact (MobMachine's
/// `declared_apply_open`), made by the actor in the step that opened it and
/// owned by the one call that opened it. Closing it, or dropping it anywhere
/// before (an opening answer that never reached its call, a call dropped in
/// its body or while it closes), closes the fact, so the mob's next apply is
/// never refused for a call that is gone. It stays armed until its close
/// command is on the actor's channel, never shorter. The close is the
/// lease's own command on the internal lane, which nothing refuses: not the
/// opening call's grants (revoked or expired mid-apply), not a Shutdown step
/// (the actor retains it, and a Shutdown that fails leaves the actor to
/// process it).
pub(in crate::runtime) struct DeclaredApplyLease {
    close: Option<crate::tokio::sync::mpsc::Sender<super::scope_gate::RoutedMobCommand>>,
}

impl DeclaredApplyLease {
    /// The lease of the fact the actor just opened: its close is sent on
    /// `command_tx`.
    pub(in crate::runtime) fn new(
        command_tx: crate::tokio::sync::mpsc::Sender<super::scope_gate::RoutedMobCommand>,
    ) -> Self {
        Self {
            close: Some(command_tx),
        }
    }

    /// Give the close up: the actor closed the fact itself.
    pub(in crate::runtime) fn disarm(&mut self) {
        self.close = None;
    }

    fn close_command() -> (
        super::scope_gate::RoutedMobCommand,
        crate::tokio::sync::oneshot::Receiver<Result<(), MobError>>,
    ) {
        let (reply_tx, reply_rx) = crate::tokio::sync::oneshot::channel();
        (
            super::scope_gate::RoutedMobCommand::internal(MobCommand::CloseDeclaredApply {
                reply_tx,
            }),
            reply_rx,
        )
    }

    /// Close the open fact, and wait for the actor's answer. The lease is
    /// disarmed only once the close command is on the actor's channel, so a
    /// call dropped while it waits for room still closes.
    async fn close(mut self) {
        let Some(command_tx) = self.close.clone() else {
            return;
        };
        let (command, reply_rx) = Self::close_command();
        let sent = command_tx.send(command).await;
        self.close = None;
        // An actor that is gone took its open fact with it.
        if sent.is_err() {
            return;
        }
        if let Ok(Err(error)) = reply_rx.await {
            tracing::warn!(
                %error,
                "closing the declared apply failed; the mob's next apply is refused until it closes"
            );
        }
    }
}

impl Drop for DeclaredApplyLease {
    fn drop(&mut self) {
        let Some(command_tx) = self.close.take() else {
            return;
        };
        let (command, _reply_rx) = Self::close_command();
        let command = match command_tx.try_send(command) {
            Ok(()) | Err(crate::tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
            Err(crate::tokio::sync::mpsc::error::TrySendError::Full(command)) => command,
        };
        // A full channel: a task sends the close once there is room.
        let close = async move {
            let _ = command_tx.send(command).await;
        };
        // The browser runtime has one local executor and no runtime handle.
        #[cfg(target_arch = "wasm32")]
        {
            crate::tokio::spawn(close);
        }
        #[cfg(not(target_arch = "wasm32"))]
        match crate::tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(close);
            }
            Err(_) => {
                tracing::warn!(
                    "a dropped declared apply could not close: no async runtime at drop"
                );
            }
        }
    }
}

/// One seat the apply owes, as the seat step takes it.
struct OwedSeat {
    spec: SpawnMemberSpec,
    /// The archived session this seat revives, if it does.
    revives: Option<SessionId>,
    /// The seat carries out a first-boot `Fresh` request.
    fresh_life: bool,
    /// The seat carries out the identity's first-boot request (`Resume` or
    /// `Fresh`).
    first_boot_request: bool,
}

impl super::MobHandle {
    /// Apply a host's declared roster of identity entries: MobMachine decides
    /// each declared identity's verdict from the declaration and its member
    /// facts, and the handle realizes it; a complete roster is then sealed
    /// and every Declared entry it does not list is unlisted. A host verb: the
    /// agent lane (and a principal acting for an agent) is refused
    /// [`MobError::ScopeDenied`]. The handle's principal must hold
    /// [`crate::ControlScope::Retire`] (and
    /// [`crate::ControlScope::SendCommand`] for the seats).
    ///
    /// Each identity's answer is typed and its own
    /// ([`DeclaredEntryOutcome`]): one identity's refusal or failure never
    /// fails the pass. The call fails as a whole only for what no identity
    /// could be answered without: a mob that is not running, the identity
    /// store's intent rows and member binding history (one read) that cannot
    /// be read now (retryable), or another apply of the mob that is running
    /// (retryable, see below).
    ///
    /// - A seated entry whose role and runtime mode match its declaration
    ///   keeps its seat, and nothing is written: its descriptive facets
    ///   (display name, labels, context, instructions) and build inputs are
    ///   the host's, and the apply stores none of them. The member's next
    ///   build applies the host's current ones only through the host's build
    ///   preparer or spawn customizer; the build inputs a seat recorded stay
    ///   as it recorded them. The labels a roster-owned declaration states
    ///   ([`DeclaredEntry::declared_labels`]) are the declaration's all the
    ///   same: the member's roster entry reads them from this apply on, and
    ///   only the entry changes. A change of placement alone keeps the seat
    ///   too: placement is read only for an identity no member holds.
    /// - An identity no member holds is seated Dormant: on the session its
    ///   member was last bound to when the identity entry's retirement
    ///   archived it (it comes back as the same identity, history kept, at
    ///   its next generation, and no wake), on a first-boot request's
    ///   session, or on a fresh session. When that archived session is gone
    ///   from the store, the identity is seated on a fresh session and the
    ///   answer carries [`HistoryUnavailable`]; a store that cannot be read
    ///   now defers it, never a fresh session. A seat that resumes a session
    ///   last built under another role than the declared one declares the
    ///   migration the roster declares from that role, so the session's next
    ///   build moves it; with no such migration declared the identity is
    ///   held ([`DeclaredEntryOutcome::RoleMigrationHeld`]) and not seated.
    ///   An archived session the store holds intact whose runtime refuses
    ///   revival is answered [`DeclaredEntryOutcome::Failed`]
    ///   ([`MobError::SessionUnavailableForResume`]) on every apply, since a
    ///   fresh session would lose its history: the host's `Fresh` first-boot
    ///   request starts the identity's fresh life instead. A worker spawned
    ///   under the name of an unlisted identity ends that identity's archived
    ///   session record, so listed again later it is seated fresh, with no
    ///   notice.
    /// - A placed or externally bound identity no member holds is hosted on
    ///   its first use, and one whose creation the host holds and that was
    ///   never created awaits its held creation: neither is seated.
    /// - A changed runtime mode is a restamp on the member's own session; a
    ///   role change with a migration declared from the member's current
    ///   role is a restamp under the new role; on a session that lives in
    ///   memory only either moves the member to a fresh session. Each waits
    ///   for the member to be idle: a busy member is deferred.
    /// - A role change with no migration declared is held
    ///   ([`crate::HostPreparationCause::RoleMigrationUndeclared`]): every
    ///   wake of the member is refused, and a Live local member's run starts
    ///   are held ([`crate::HostRunStartHoldReason::HostPreparation`]), so
    ///   its run in flight finishes, never preempted, no new run starts under
    ///   its previous role, and the mob releases it when idle. A placed
    ///   member's runs start on its member host, which these holds do not
    ///   reach: a Live placed member keeps serving under its previous role
    ///   until an apply ends the hold. On a session service without the
    ///   retained metadata seam, an archived session's role cannot be read,
    ///   so a revival on it is refused typed (`SessionError::Unsupported`);
    ///   the host's `Fresh` first-boot request starts the identity's fresh
    ///   life instead. The explicit
    ///   resume leaves it alone. An apply that restores the role ends the
    ///   hold at its verdict; one that declares the move ends it in the step
    ///   that commits the new role, so a deferred or refused restamp keeps it.
    /// - A legacy member listed under its own name is adopted as an entry
    ///   first ([`Self::adopt_legacy_identity_entry`]); a worker holding a
    ///   listed name refuses that identity alone. A complete roster also
    ///   offers MobMachine each member it does not list whose spawn row
    ///   carries a legacy mark, and MobMachine decides: a member with both
    ///   marks (the durable-identity continuity marker and the legacy
    ///   identity label naming it) that no host's intent row names is
    ///   adopted, so the seal unlists the entry and retires the member, or,
    ///   placed on a member host or bound to no session, retired at its
    ///   incarnation without becoming an entry
    ///   ([`UnlistedEntryOutcome::Retired`]); one retiring already is
    ///   answered [`UnlistedEntryOutcome::NotAdopted`]; a member with one
    ///   mark only, or one a host's intent row names, is left as it is.
    /// - No member is built from a declaration of the identity's lifecycle
    ///   facts only ([`DeclaredBuild::FactsOnly`]): a verdict that would seat
    ///   it, rotate its member onto a fresh session, migrate it to another
    ///   role on its own session or start its first-boot fresh life answers
    ///   [`DeclaredEntryOutcome::BuildRequired`] and takes no member step;
    ///   the host declares it again with its composed build. A role
    ///   migration's successor builds with the declaration's build inputs.
    /// - A store-owned identity's name is left as it is, with a typed note
    ///   ([`DeclaredEntryOutcome::Noted`] with
    ///   [`DeclaredEntryNote::OwnedByStore`]): a quiet steady state that
    ///   retires nothing. A removed identity's name and a name whose entry
    ///   this build cannot read are refused for that identity alone
    ///   ([`DeclaredEntryRefusal::NameTombstoned`],
    ///   [`DeclaredEntryRefusal::NameUnreadable`]).
    /// - A candidate composition answers every identity refused and writes
    ///   nothing.
    /// - A partial roster that carries a roster-owned identity's change
    ///   ([`DeclaredRoster::with_change`]) writes the change's receipt in its
    ///   declaration step's transaction, with each identity the step
    ///   answered (a `Kept` answer included), and answers it
    ///   ([`DeclaredRosterOutcome::receipt`]); a retry of the operation with
    ///   the same request answers that receipt, another request under it is
    ///   refused ([`super::IdentityChangeRefusal::OperationReused`]), and so
    ///   is a change while the host holds the mob's identity changes. Such a
    ///   roster declares at most [`DECLARED_APPLY_CHUNK`] identities, in one
    ///   step.
    ///
    /// A complete roster is sealed after the last chunk: a Declared entry it
    /// does not list whose member is seated is retired (its start row records
    /// the cause [`super::MemberRetirementCause::Unlisted`]), and the end of
    /// the retirement ends the entry; one no member holds is removed at once.
    /// A worker is never unlisted, but for an unlisted legacy member
    /// MobMachine adopted first (above), and neither is a created entry.
    /// An entry whose member's retirement started for another reason is left
    /// to it: the entry outlives that retirement, unseated, and a later
    /// complete apply removes it. An entry whose spawn is still in flight is
    /// left to a later complete apply, and the answer does not name it: once
    /// the spawn completes, that apply retires the member; when the spawn
    /// fails, the entry is left unseated, and that apply removes it.
    ///
    /// The apply decides and seats in chunks of [`DECLARED_APPLY_CHUNK`]
    /// identities, each one MobMachine step. Applies of one mob run one at a
    /// time, a store-owned identity's update included: a call while another
    /// apply of the mob runs is refused [`MobError::LifecycleOperationPending`],
    /// retryable, and writes nothing.
    ///
    /// Between a restart and the first apply after it, MobMachine knows only
    /// the entries its journal rows record: the seated ones, and those whose
    /// member a retirement other than the seal's ended (unseated, with the
    /// session the retirement archived). An entry no member ever held and a
    /// role hold are declared again by that apply; until then, a member whose
    /// role the host moved while the process was down is not held, and a
    /// peer delivery can wake it under its previous role.
    pub async fn apply_declared_roster(
        &self,
        roster: DeclaredRoster,
    ) -> Result<DeclaredRosterOutcome, MobError> {
        self.run_declared_apply(roster, None)
            .await
            .map(|(outcome, _)| outcome)
    }

    /// What [`Self::apply_declared_roster`] would decide for each identity
    /// `roster` declares, read without applying it: MobMachine's verdict for
    /// each declaration, decided on a copy of its state that is dropped with
    /// the read. Nothing is declared, seated, restamped, moved, unlisted,
    /// journaled or woken, no legacy member is adopted, and no apply of the
    /// mob is opened, so a preview never refuses an apply and is never
    /// refused for one. A read: the handle's principal must hold
    /// [`crate::ControlScope::List`], and the agent lane (and a principal
    /// acting for an agent) is refused [`MobError::ScopeDenied`], as for the
    /// apply.
    ///
    /// The verdicts are the ones an authoritative composition's apply gives
    /// the same declarations over the same state
    /// ([`DeclaredEntryPreview::Verdict`]); a candidate composition answers
    /// them too. They are decided from the observations the apply reads (the
    /// identity store's intent rows and the member binding history in one
    /// read, the session service's durability, the role the session an
    /// unseated identity's seat would resume was last built under, a listed
    /// legacy member's marks), read here as the apply reads them. An
    /// identity whose observation cannot be read is answered
    /// [`DeclaredEntryPreview::Undecided`] for itself alone; the read of the
    /// intent rows and the binding history fails the preview as it fails
    /// the apply.
    ///
    /// A mob that reads Stopped is previewed as after its resume: the copy
    /// takes MobMachine's own resume first, and the mob stays stopped
    /// ([`DeclaredRosterPreview::decided_as_resumed`]). So a host reads what
    /// its roster's apply would decide at the mob's next start without
    /// starting it. A resume the machine does not admit now, and a mob that
    /// is completed or destroyed, are answered
    /// [`MobError::InvalidTransition`]; a mob whose lifecycle phase moved
    /// while a roster of several chunks was previewed is answered
    /// [`MobError::LifecycleOperationPending`], retryable.
    ///
    /// The preview does not answer what a complete roster's seal would
    /// unlist ([`DeclaredRoster::complete`] is not read: the roster's
    /// declarations alone are decided), nor how a verdict would be realized
    /// (a member that is busy, a build that fails, a session gone from the
    /// store when its seat is taken). It does report the session an
    /// identity no member holds would be seated on by resuming it, as the
    /// apply observes it before deciding
    /// ([`DeclaredRosterPreview::resumes`]).
    /// A roster that carries a change ([`DeclaredRoster::with_change`]) is
    /// refused: a preview writes no receipt.
    ///
    /// A preview is no decision, and guarantees nothing of a later apply or
    /// start of the mob: each decides again on the state it finds.
    pub async fn preview_declared_roster(
        &self,
        roster: DeclaredRoster,
    ) -> Result<DeclaredRosterPreview, MobError> {
        self.admit_control_scope_for(
            mob_dsl::ControlScope::List,
            ScopeAdmissionSubject::DeclaredApply,
        )
        .await?;
        let DeclaredRoster {
            entries,
            complete: _,
            role_migrations,
            first_boot_requests,
            change,
        } = roster;
        if change.is_some() {
            return Err(super::identity_change::refused(
                super::IdentityChangeRefusal::InvalidRequest {
                    problem: "a roster that carries a change is applied, not previewed".to_string(),
                },
            ));
        }
        let mut preview = DeclaredRosterPreview::default();

        // One declaration per identity, as the apply takes them: an identity
        // declared twice is refused, and so is a first-boot request for an
        // identity the roster does not declare.
        let mut listed = BTreeSet::new();
        let mut duplicated = BTreeSet::new();
        for entry in &entries {
            if !listed.insert(entry.spec.identity.clone()) {
                duplicated.insert(entry.spec.identity.clone());
            }
        }
        let mut declared: BTreeMap<AgentIdentity, DeclaredEntry> = BTreeMap::new();
        for entry in entries {
            if duplicated.contains(&entry.spec.identity) {
                continue;
            }
            declared.insert(entry.spec.identity.clone(), entry);
        }
        for identity in duplicated {
            preview.entries.insert(
                identity,
                DeclaredEntryPreview::Refused(DeclaredEntryRefusal::DuplicateDeclaration),
            );
        }
        for identity in first_boot_requests.keys() {
            if !listed.contains(identity) {
                preview.entries.insert(
                    identity.clone(),
                    DeclaredEntryPreview::Refused(DeclaredEntryRefusal::UndeclaredFirstBootRequest),
                );
            }
        }

        // The apply's raw observations, read as the apply reads them.
        let history = self.declared_apply_history().await?;
        let intent_managed = declared_apply_intent_managed(history.as_ref(), &declared);
        let session_memory_only = !self.session_service.keeps_durable_member_sessions();

        // A listed legacy member is offered MobMachine's adoption on the
        // preview's copy: its observation is read from the history the
        // preview read, and nothing is adopted in the mob.
        let mut legacy_observed: BTreeMap<
            AgentIdentity,
            super::identity_entry::ObservedLegacyMember,
        > = BTreeMap::new();
        let mut legacy_intent_rows = BTreeSet::new();
        for identity in self.listed_legacy_members(&declared, &intent_managed) {
            match observed_listed_legacy_member(history.as_ref(), &identity) {
                Ok((observed, intent_row)) => {
                    if intent_row {
                        legacy_intent_rows.insert(identity.clone());
                    }
                    legacy_observed.insert(identity, observed);
                }
                Err(error) => {
                    declared.remove(&identity);
                    preview
                        .entries
                        .insert(identity, DeclaredEntryPreview::Undecided(error));
                }
            }
        }

        let mut resume_session_roles: BTreeMap<AgentIdentity, ProfileName> = BTreeMap::new();
        for (identity, session_id) in
            self.declared_resume_sessions(&declared, &first_boot_requests, session_memory_only)
        {
            let observed = match session_id {
                Ok(session_id) => self
                    .resume_session_role(&session_id)
                    .await
                    .map(|role| (session_id, role)),
                Err(error) => Err(error),
            };
            match observed {
                Ok((session_id, last_built_under)) => {
                    if let Some(role) = &last_built_under {
                        resume_session_roles.insert(identity.clone(), role.clone());
                    }
                    preview.resumes.insert(
                        identity,
                        DeclaredResume {
                            session_id,
                            last_built_under,
                        },
                    );
                }
                Err(error) => {
                    declared.remove(&identity);
                    preview
                        .entries
                        .insert(identity, DeclaredEntryPreview::Undecided(error));
                }
            }
        }

        // Every declaration is formed before the first actor step: no borrow
        // of the roster or of an observation is held across the actor's
        // answers, so the preview is a `Send` future a host can spawn.
        let declarations: Vec<PreviewedDeclaration> = {
            let observations = DeclarationObservations {
                role_migrations: &role_migrations,
                first_boot_requests: &first_boot_requests,
                intent_managed: &intent_managed,
                session_memory_only,
                resume_session_roles: &resume_session_roles,
                legacy_observed: &legacy_observed,
            };
            declared
                .values()
                .map(|entry| PreviewedDeclaration {
                    declaration: observations.declaration_of(entry),
                    legacy_intent_row: legacy_intent_rows.contains(&entry.spec.identity),
                })
                .collect()
        };
        let mut declarations = declarations.into_iter().peekable();

        // Each chunk is decided in one actor step, on a copy of its own:
        // one identity's verdict does not depend on another's declaration.
        // A roster with no declaration left is still asked once, for the
        // phase the preview is of.
        let chunk_size = self.declared_apply_chunk();
        let mut decided_as_resumed = None;
        loop {
            let chunk: Vec<PreviewedDeclaration> = declarations.by_ref().take(chunk_size).collect();
            let decided = self
                .send_actor_command(|reply_tx| MobCommand::PreviewDeclaredEntries {
                    declarations: chunk,
                    reply_tx,
                })
                .await??;
            if *decided_as_resumed.get_or_insert(decided.decided_as_resumed)
                != decided.decided_as_resumed
            {
                return Err(MobError::LifecycleOperationPending {
                    intent: "preview a declared roster while the mob's lifecycle phase moves"
                        .to_string(),
                });
            }
            for PreviewedVerdict {
                agent_identity,
                verdict,
            } in decided.verdicts
            {
                let entry = match verdict {
                    Ok(verdict) => DeclaredEntryPreview::of_machine(&agent_identity, verdict),
                    Err(error) => DeclaredEntryPreview::Undecided(error),
                };
                preview.entries.insert(agent_identity, entry);
            }
            if declarations.peek().is_none() {
                break;
            }
        }
        preview.decided_as_resumed = decided_as_resumed.unwrap_or(false);
        Ok(preview)
    }

    /// Run one declared apply of `roster` under the mob's apply lease, with
    /// the store-owned update `update` it carries out, if any (see
    /// [`Self::apply_declared_roster`]): the answer, and what the apply's
    /// declaration step answered of its change (a roster-owned identity's or
    /// the update).
    pub(super) async fn run_declared_apply(
        &self,
        roster: DeclaredRoster,
        update: Option<super::identity_change::DeclaredChangeWrite>,
    ) -> Result<
        (
            DeclaredRosterOutcome,
            Option<super::identity_change::DeclaredChangeAnswer>,
        ),
        MobError,
    > {
        self.admit_control_scope_for(
            mob_dsl::ControlScope::Retire,
            ScopeAdmissionSubject::DeclaredApply,
        )
        .await?;
        // What this entry observes for each declared member's seat record.
        let mut roster = roster;
        for entry in &mut roster.entries {
            entry.spec.observe_seat_entry(self, false);
        }
        // One apply of the mob at a time (MobMachine's open fact): a second
        // one while this one runs is refused, typed and retryable. The open
        // fact is closed whatever the outcome, and when this call is dropped
        // at any point (the lease the actor answers with).
        let opening = self
            .send_actor_command(|reply_tx| MobCommand::OpenDeclaredApply { reply_tx })
            .await??;
        let lease = match opening {
            DeclaredApplyOpening::Opened(lease) => lease,
            DeclaredApplyOpening::Busy => {
                return Err(MobError::LifecycleOperationPending {
                    intent: "apply a declared roster while another apply of this mob runs"
                        .to_string(),
                });
            }
        };
        let outcome = self.apply_open_declared_roster(roster, update).await;
        lease.close().await;
        outcome
    }

    /// Unlist one roster-owned identity, decided by MobMachine on that
    /// identity alone (`UnlistIdentityEntry`), as a complete roster's seal
    /// decides an unlisted Declared entry: its member retires (the journal
    /// records the cause [`super::MemberRetirementCause::Unlisted`]) and the
    /// end of the retirement ends the entry, or an entry no member holds ends
    /// at once. No other entry is read or changed, so an entry recorded
    /// meanwhile (a spawn's, an adoption's) stays listed. No tombstone is
    /// written: its archived session record outlives the entry and holds the
    /// name (a store-owned create of it is refused), so listing it again
    /// ([`Self::apply_declared_roster`] with a partial roster) seats it on
    /// its own session. This is a roster-owned identity's archive, and its
    /// re-list the unarchive. An identity that is no Declared entry is left
    /// as it is, and the outcome names nothing; one whose spawn, retirement,
    /// removal or held construction is in flight is refused
    /// [`MobError::LifecycleOperationPending`], retryable, and nothing
    /// changes.
    pub async fn unlist_declared_identity(
        &self,
        identity: &AgentIdentity,
    ) -> Result<DeclaredRosterOutcome, MobError> {
        self.admit_control_scope_for(
            mob_dsl::ControlScope::Retire,
            ScopeAdmissionSubject::DeclaredApply,
        )
        .await?;
        // One apply of the mob at a time, as a complete roster's.
        let opening = self
            .send_actor_command(|reply_tx| MobCommand::OpenDeclaredApply { reply_tx })
            .await??;
        let lease = match opening {
            DeclaredApplyOpening::Opened(lease) => lease,
            DeclaredApplyOpening::Busy => {
                return Err(MobError::LifecycleOperationPending {
                    intent: "unlist a declared identity while another apply of this mob runs"
                        .to_string(),
                });
            }
        };
        #[cfg(test)]
        super::identity_change::pass_change_step_hold_for_test(self.mob_id(), "unlist").await;
        let result = self.unlist_open_declared_identity(identity).await;
        lease.close().await;
        result
    }

    /// The body of [`Self::unlist_declared_identity`], under its open fact:
    /// MobMachine's verdict for the identity, realized.
    async fn unlist_open_declared_identity(
        &self,
        identity: &AgentIdentity,
    ) -> Result<DeclaredRosterOutcome, MobError> {
        let verdict = self
            .send_actor_command(|reply_tx| {
                MobCommand::IdentityChange(Box::new(
                    super::identity_change::IdentityChangeCommand::Unlist {
                        identity: identity.clone(),
                        reply_tx,
                    },
                ))
            })
            .await??;
        let mut outcome = DeclaredRosterOutcome::default();
        match verdict {
            mob_dsl::UnlistEntryVerdict::Retiring => {
                let answer = match self.retire(identity.clone()).await {
                    Ok(()) => UnlistedEntryOutcome::Retired,
                    Err(error) => UnlistedEntryOutcome::Failed { error },
                };
                outcome.unlisted.insert(identity.clone(), answer);
            }
            mob_dsl::UnlistEntryVerdict::Removed => {
                outcome
                    .unlisted
                    .insert(identity.clone(), UnlistedEntryOutcome::Removed);
            }
            mob_dsl::UnlistEntryVerdict::Deferred => {
                return Err(MobError::LifecycleOperationPending {
                    intent: format!(
                        "unlist '{identity}' while its spawn, retirement, removal or held \
                         construction is in flight"
                    ),
                });
            }
            // A candidate composition unlists nothing, and a name that is no
            // readable Declared entry is left as it is.
            mob_dsl::UnlistEntryVerdict::NotADeclaredEntry
            | mob_dsl::UnlistEntryVerdict::NonAuthoritative => {}
            // The actor answers a mob that is not running with its own
            // invalid transition.
            mob_dsl::UnlistEntryVerdict::MobNotRunning => {
                return Err(MobError::Internal(
                    "the unlist answered a mob that is not running".to_string(),
                ));
            }
        }
        Ok(outcome)
    }

    /// The body of [`Self::run_declared_apply`], under its open fact.
    async fn apply_open_declared_roster(
        &self,
        roster: DeclaredRoster,
        update: Option<super::identity_change::DeclaredChangeWrite>,
    ) -> Result<
        (
            DeclaredRosterOutcome,
            Option<super::identity_change::DeclaredChangeAnswer>,
        ),
        MobError,
    > {
        let DeclaredRoster {
            entries,
            complete,
            role_migrations,
            first_boot_requests,
            change,
        } = roster;
        let mut outcome = DeclaredRosterOutcome::default();
        // The change the apply carries out: a roster-owned identity's
        // (written with a partial roster's one declaration step), or a
        // store-owned identity's update.
        let change = match (change, update) {
            (Some(_), Some(_)) => {
                return Err(MobError::Internal(
                    "a declared apply carried a roster change and a store-owned update".into(),
                ));
            }
            (Some(change), None) => {
                if complete {
                    return Err(super::identity_change::refused(
                        super::IdentityChangeRefusal::InvalidRequest {
                            problem: "a roster-owned identity's change is applied by a partial \
                                      roster"
                                .to_string(),
                        },
                    ));
                }
                Some(super::identity_change::DeclaredChangeWrite::roster(change))
            }
            (None, update) => update,
        };
        if change.is_some() && entries.len() > self.declared_apply_chunk() {
            return Err(super::identity_change::refused(
                super::IdentityChangeRefusal::BatchTooLarge {
                    max: self.declared_apply_chunk(),
                },
            ));
        }

        // One declaration per identity: an identity declared twice is
        // refused, and stays listed.
        let mut listed = BTreeSet::new();
        let mut duplicated = BTreeSet::new();
        for entry in &entries {
            if !listed.insert(entry.spec.identity.clone()) {
                duplicated.insert(entry.spec.identity.clone());
            }
        }
        let mut declared: BTreeMap<AgentIdentity, DeclaredEntry> = BTreeMap::new();
        for mut entry in entries {
            if duplicated.contains(&entry.spec.identity) {
                continue;
            }
            // The labels a roster-owned declaration names are the
            // declaration's on every member the apply builds from its spec.
            entry.seat_declared_labels();
            declared.insert(entry.spec.identity.clone(), entry);
        }
        for identity in &duplicated {
            outcome.entries.insert(
                identity.clone(),
                DeclaredEntryOutcome::Refused {
                    refusal: DeclaredEntryRefusal::DuplicateDeclaration,
                },
            );
        }
        for identity in first_boot_requests.keys() {
            if !listed.contains(identity) {
                outcome.entries.insert(
                    identity.clone(),
                    DeclaredEntryOutcome::Refused {
                        refusal: DeclaredEntryRefusal::UndeclaredFirstBootRequest,
                    },
                );
            }
        }

        // The raw observations MobMachine decides by: the identity store's
        // intent rows, read once with the member binding history (a read
        // that fails fails the pass, never reads as no row), and the session
        // service's durability.
        let history = self.declared_apply_history().await?;
        let intent_managed = declared_apply_intent_managed(history.as_ref(), &declared);
        let session_memory_only = !self.session_service.keeps_durable_member_sessions();

        // A legacy member listed under its own name is adopted first, once:
        // MobMachine then declares it as the entry it is. A store-owned
        // update's declaration adopts nothing: its identity is the store's.
        // The identity's declaration carries the observation the adoption
        // decided on: a candidate composition adopts nothing, and MobMachine
        // decides the verdict it reports an authoritative composition would
        // give on the basis that composition's adoption gives.
        let legacy = self.listed_legacy_members(&declared, &intent_managed);
        let mut legacy_observed: BTreeMap<
            AgentIdentity,
            super::identity_entry::ObservedLegacyMember,
        > = BTreeMap::new();
        for identity in legacy {
            match self.adopt_listed_legacy_member(&identity).await {
                Ok((_, Some(observed))) => {
                    legacy_observed.insert(identity, observed);
                }
                Ok((_, None)) => {}
                Err(error) => {
                    declared.remove(&identity);
                    outcome.entries.insert(identity, failure_outcome(error));
                }
            }
        }
        // A complete roster also offers MobMachine each member it does not
        // list that carries a legacy mark: members a host seated under their
        // identities before identity entries existed, whose identities the
        // roster dropped before this build first applied it. MobMachine
        // decides from the adoption's own observation (both marks and no
        // host's intent row): it adopts the member, so the seal unlists the
        // entry and retires it, or retires one placed or bound to no session
        // at its incarnation without its adoption, or answers a retiring one
        // not adoptable; a member with one mark, or one an intent row names,
        // is a host's own and left as it is. Each candidate is first observed
        // in the history the pass read: one read for the whole pass, and a
        // fresh one only after a stale answer.
        if complete {
            for identity in self.unlisted_legacy_candidates(history.as_ref(), &listed) {
                let answer = match self
                    .adopt_observed_legacy_member(&identity, false, history.as_ref())
                    .await
                {
                    Ok((
                        generation,
                        _,
                        mob_dsl::LegacyIdentityEntryAdoptionKind::RetireUnadopted,
                    )) => {
                        match self
                            .retire_unadopted_legacy_member(&identity, generation)
                            .await
                        {
                            Ok(()) => UnlistedEntryOutcome::Retired,
                            Err(error) => UnlistedEntryOutcome::Failed { error },
                        }
                    }
                    // The one unlisted legacy member MobMachine does not
                    // adopt: its retirement started already.
                    Ok((_, _, mob_dsl::LegacyIdentityEntryAdoptionKind::NotAdoptable)) => {
                        UnlistedEntryOutcome::NotAdopted {
                            reason: NotAdoptedReason::Retiring,
                        }
                    }
                    // Adopted: the seal answers it. Any other verdict leaves
                    // the member as it is.
                    Ok(_) => continue,
                    Err(error) => UnlistedEntryOutcome::Failed { error },
                };
                outcome.unlisted.insert(identity, answer);
            }
        }

        // The role the session each unseated identity's seat would resume was
        // last built under (its first-boot request's session, or its archived
        // session): the raw observation MobMachine decides a role move by. A
        // store that cannot be read now defers the identity, never reads as
        // no role.
        let mut resume_session_roles: BTreeMap<AgentIdentity, ProfileName> = BTreeMap::new();
        for (identity, session_id) in
            self.declared_resume_sessions(&declared, &first_boot_requests, session_memory_only)
        {
            let observed = match session_id {
                Ok(session_id) => self.resume_session_role(&session_id).await,
                Err(error) => Err(error),
            };
            match observed {
                Ok(Some(role)) => {
                    resume_session_roles.insert(identity, role);
                }
                Ok(None) => {}
                // A store-owned update is decided with its identity's facts
                // or not at all: nothing is written.
                Err(error)
                    if change.as_ref().is_some_and(
                        super::identity_change::DeclaredChangeWrite::is_store_owned_update,
                    ) =>
                {
                    return Err(error);
                }
                Err(error) => {
                    declared.remove(&identity);
                    outcome.entries.insert(identity, failure_outcome(error));
                }
            }
        }

        let observations = DeclarationObservations {
            role_migrations: &role_migrations,
            first_boot_requests: &first_boot_requests,
            intent_managed: &intent_managed,
            session_memory_only,
            resume_session_roles: &resume_session_roles,
            legacy_observed: &legacy_observed,
        };
        let declarations: Vec<IdentityDeclaration> = declared
            .values()
            .map(|entry| observations.declaration_of(entry))
            .collect();
        let (verdicts, change) = self.declare_identity_entries(declarations, change).await?;
        outcome.receipt = change.as_ref().map(|answer| answer.receipt().clone());
        // A replayed store-owned update realizes nothing again.
        if matches!(
            change,
            Some(super::identity_change::DeclaredChangeAnswer::Replayed(_))
        ) && verdicts.is_empty()
        {
            return Ok((outcome, change));
        }

        // Realize each verdict.
        let mut seats: Vec<OwedSeat> = Vec::new();
        for DeclarationVerdict {
            agent_identity,
            verdict,
        } in verdicts
        {
            let Some(entry) = declared.get(&agent_identity) else {
                continue;
            };
            let request = first_boot_requests.get(&agent_identity);
            let DecidedDeclaration {
                build_release,
                verdict,
                runtime_mode,
                archived_session,
                would_be,
            } = match verdict {
                Ok(decided) => decided,
                Err(error) => {
                    outcome
                        .entries
                        .insert(agent_identity, failure_outcome(error));
                    continue;
                }
            };
            if let Some(release) = build_release {
                let answer = match release.await {
                    Ok(Ok(())) => DeclaredEntryOutcome::Kept,
                    Ok(Err(error)) => failure_outcome(error),
                    Err(_) => failure_outcome(MobError::LifecycleOperationPending {
                        intent: format!("release of member '{agent_identity}' after a build edit"),
                    }),
                };
                outcome.entries.insert(agent_identity, answer);
                continue;
            }
            match (verdict, request) {
                // A store-owned update of an archived or pending identity:
                // its row is the whole change, and no member is acted on.
                (mob_dsl::IdentityEntryVerdict::RecordOnly, _) => {}
                // A candidate composition declares nothing: its refusal
                // carries the verdict MobMachine reports an authoritative
                // composition would give.
                (mob_dsl::IdentityEntryVerdict::RefusedNonAuthoritative, _) => {
                    let answer = match would_be.and_then(DeclaredEntryVerdict::of_authoritative) {
                        Some(would_be) => DeclaredEntryOutcome::Refused {
                            refusal: DeclaredEntryRefusal::NonAuthoritative { would_be },
                        },
                        None => DeclaredEntryOutcome::Failed {
                            error: MobError::Internal(format!(
                                "MobMachine refused '{agent_identity}' as a candidate's \
                                 declaration without the verdict it would give \
                                 ({would_be:?})"
                            )),
                        },
                    };
                    outcome.entries.insert(agent_identity, answer);
                }
                // A member is never built from a declaration of facts only:
                // the seat waits for the host's composed build, and nothing
                // of the seat is done (an archived session is not let go).
                (mob_dsl::IdentityEntryVerdict::SeatOwed, _)
                    if !entry.build.carries_member_build() =>
                {
                    outcome
                        .entries
                        .insert(agent_identity, DeclaredEntryOutcome::BuildRequired);
                }
                // An unseated identity owed its seat: on a first-boot
                // request's session, on its archived session, or fresh.
                (mob_dsl::IdentityEntryVerdict::SeatOwed, request) => {
                    match self
                        .owed_seat(
                            entry,
                            request,
                            archived_session,
                            session_memory_only,
                            resume_session_roles.get(&agent_identity),
                        )
                        .await
                    {
                        Ok(seat) => seats.push(seat),
                        Err(error) => {
                            outcome
                                .entries
                                .insert(agent_identity, failure_outcome(error));
                        }
                    }
                }
                // A seated member with a first-boot Fresh request starts its
                // fresh life under the declared spec, once it is idle.
                (
                    mob_dsl::IdentityEntryVerdict::Kept
                    | mob_dsl::IdentityEntryVerdict::RuntimeModeRestamp
                    | mob_dsl::IdentityEntryVerdict::RoleMigrate
                    | mob_dsl::IdentityEntryVerdict::RoleRotate
                    | mob_dsl::IdentityEntryVerdict::RoleMigrationHeld,
                    Some(FirstBootRequest::Fresh),
                ) if self.seated_now(&agent_identity) => {
                    // The fresh life is a rotation built from the spec.
                    if !entry.build.carries_member_build() {
                        outcome
                            .entries
                            .insert(agent_identity, DeclaredEntryOutcome::BuildRequired);
                        continue;
                    }
                    let answer = self.fresh_life_of_seated(entry).await;
                    if matches!(answer, DeclaredEntryOutcome::FreshLife { .. }) {
                        outcome
                            .first_boot_requests_carried_out
                            .insert(agent_identity.clone());
                    }
                    outcome.entries.insert(agent_identity, answer);
                }
                (verdict, request) => {
                    // A seated member carries out its first-boot Resume
                    // request: the declaration's own step ended its first-boot
                    // preparation, so no wake meets a window without a role
                    // hold. A hosted or held identity's request is its host's
                    // creation to carry out.
                    if matches!(request, Some(FirstBootRequest::Resume { .. }))
                        && matches!(
                            verdict,
                            mob_dsl::IdentityEntryVerdict::Kept
                                | mob_dsl::IdentityEntryVerdict::RuntimeModeRestamp
                                | mob_dsl::IdentityEntryVerdict::RoleMigrate
                                | mob_dsl::IdentityEntryVerdict::RoleRotate
                                | mob_dsl::IdentityEntryVerdict::RoleMigrationHeld
                        )
                        && self.seated_now(&agent_identity)
                    {
                        outcome
                            .first_boot_requests_carried_out
                            .insert(agent_identity.clone());
                    }
                    let answer = self
                        .realize_verdict(
                            entry,
                            verdict,
                            runtime_mode,
                            resume_session_roles.get(&agent_identity),
                        )
                        .await;
                    outcome.entries.insert(agent_identity, answer);
                }
            }
        }

        // The owed seats, in chunks; a seat whose archived session is gone
        // from the store is seated fresh, with the notice.
        let fresh_after_loss = self.realize_seats(seats, &mut outcome).await;
        if !fresh_after_loss.is_empty() {
            let lost = self.realize_seats(fresh_after_loss, &mut outcome).await;
            for seat in lost {
                outcome.entries.insert(
                    seat.spec.identity.clone(),
                    DeclaredEntryOutcome::Failed {
                        error: MobError::Internal(format!(
                            "the fresh seat of '{}' after the loss of its archived session \
                             found its session lost again",
                            seat.spec.identity
                        )),
                    },
                );
            }
        }

        if complete {
            let intent_named = self.declared_apply_intent_named_entries(history.as_ref());
            self.seal_declared_roster(listed, intent_named, &mut outcome)
                .await?;
        }
        Ok((outcome, change))
    }

    /// The declared identities the apply offers MobMachine's legacy adoption
    /// before their declaration: listed by a roster (never a store-owned
    /// update's identity), held by a member that is no identity entry, and
    /// named by no host's identity intent row (`intent_managed`). Read from
    /// the published machine state.
    fn listed_legacy_members(
        &self,
        declared: &BTreeMap<AgentIdentity, DeclaredEntry>,
        intent_managed: &BTreeSet<AgentIdentity>,
    ) -> Vec<AgentIdentity> {
        let state = self.machine_state_watch_rx.borrow();
        declared
            .iter()
            .filter(|(identity, entry)| {
                let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
                !entry.spec.created_custody
                    && state.identity_to_runtime.contains_key(&dsl_identity)
                    && !state.identity_entry_origins.contains_key(&dsl_identity)
                    && !intent_managed.contains(*identity)
            })
            .map(|(identity, _)| identity.clone())
            .collect()
    }

    /// The session each declared identity no member holds would be seated
    /// on by resuming it: its first-boot `Resume` request's session, or (with
    /// no request, on a service that keeps durable sessions) the archived
    /// session MobMachine recorded for it. A seated identity, a `Fresh`
    /// request and a fresh seat resume none. Read from the published machine
    /// state; a record that does not parse is the identity's own error.
    fn declared_resume_sessions(
        &self,
        declared: &BTreeMap<AgentIdentity, DeclaredEntry>,
        first_boot_requests: &BTreeMap<AgentIdentity, FirstBootRequest>,
        session_memory_only: bool,
    ) -> Vec<(AgentIdentity, Result<SessionId, MobError>)> {
        let state = self.machine_state_watch_rx.borrow();
        declared
            .iter()
            .filter_map(|(identity, entry)| {
                let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
                if state.identity_to_runtime.contains_key(&dsl_identity) {
                    return None;
                }
                // A store-owned identity archived or awaiting its host's
                // preparation is declared record only: the seat its unarchive
                // or its settle takes observes the session it resumes.
                if entry.spec.created_custody
                    && matches!(
                        state.identity_entry_unseated.get(&dsl_identity),
                        Some(
                            mob_dsl::UnseatedEntryCause::Archived
                                | mob_dsl::UnseatedEntryCause::PreparationPending
                        )
                    )
                {
                    return None;
                }
                let session = match first_boot_requests.get(identity) {
                    Some(FirstBootRequest::Resume { session_id }) => Ok(session_id.clone()),
                    Some(FirstBootRequest::Fresh) => return None,
                    None if session_memory_only => return None,
                    None => {
                        let archived = state.identity_entry_archived_sessions.get(&dsl_identity)?;
                        SessionId::parse(&archived.0).map_err(|error| {
                            MobError::Internal(format!(
                                "'{identity}' holds an invalid archived session record: {error}"
                            ))
                        })
                    }
                };
                Some((identity.clone(), session))
            })
            .collect()
    }

    /// The role `session_id` was last built under, as its owner records it
    /// (archived sessions included). `None` for a session no build created,
    /// or one that records no role. A service without the retained metadata
    /// seam is read through its ordinary metadata read, which sees only a
    /// session that is not archived: a session it does not see is refused
    /// typed (`SessionError::Unsupported`), never read as one with no role,
    /// unless MobMachine records that no build created it.
    pub(super) async fn resume_session_role(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<ProfileName>, MobError> {
        let metadata = match self
            .session_service
            .load_retained_session_metadata(session_id)
            .await
        {
            Ok(metadata) => metadata,
            Err(meerkat_core::service::SessionError::Unsupported(reason)) => {
                let metadata = self
                    .session_service
                    .load_persisted_session_metadata(session_id)
                    .await
                    .map_err(MobError::SessionError)?;
                let never_built = super::boot_plan::domain_seat_session_never_born(
                    &self.machine_state_watch_rx.borrow(),
                    session_id,
                );
                if metadata.is_none() && !never_built {
                    return Err(MobError::SessionError(
                        meerkat_core::service::SessionError::Unsupported(format!(
                            "the role session {session_id} was last built under cannot be \
                             read without the retained metadata seam: {reason}"
                        )),
                    ));
                }
                metadata
            }
            Err(error) => return Err(MobError::SessionError(error)),
        };
        Ok(metadata
            .and_then(|view| view.session_metadata)
            .and_then(|metadata| {
                crate::build::stored_member_role_name(&metadata).map(ProfileName::from)
            }))
    }

    /// The Declared entries a host's identity intent row names, readable or
    /// not, in the apply's one read (`history`): the seal leaves them as they
    /// are, since the roster does not own them (an adoption takes the entry
    /// over, and a row this build cannot read is never driven). A mob
    /// without an identity store names none.
    fn declared_apply_intent_named_entries(
        &self,
        history: Option<&super::MemberBindingHistory>,
    ) -> BTreeSet<AgentIdentity> {
        let Some(history) = history else {
            return BTreeSet::new();
        };
        let entries: Vec<AgentIdentity> = self
            .machine_state_watch_rx
            .borrow()
            .identity_entry_origins
            .keys()
            .map(|identity| AgentIdentity::from(identity.0.as_str()))
            .collect();
        entries
            .into_iter()
            .filter(|identity| {
                matches!(
                    history.identity_management(identity),
                    super::MemberIdentityManagement::IntentManaged
                        | super::MemberIdentityManagement::IntentUnreadable
                )
            })
            .collect()
    }

    /// The member binding history the apply reads its raw observations
    /// from, with the identity store's intent rows in the same store read:
    /// `None` for a mob without an identity store. A read that fails fails
    /// the pass.
    async fn declared_apply_history(
        &self,
    ) -> Result<Option<super::MemberBindingHistory>, MobError> {
        let Some(store) = self.identity_member.as_ref() else {
            return Ok(None);
        };
        Ok(Some(
            self.member_binding_fold
                .read(store.as_ref(), self.mob_id())
                .await?,
        ))
    }

    /// The members a complete roster offers MobMachine's legacy adoption:
    /// seated, no identity entry, not `listed`, and the spawn row of the
    /// last binding of the identity in `history` carries a legacy mark
    /// ([`super::identity_entry::LegacyRosterMarks::any`]): a member with
    /// neither is no legacy member under any of MobMachine's rules.
    /// MobMachine decides each from the adoption's own observation. A mob
    /// without an identity store has none.
    fn unlisted_legacy_candidates(
        &self,
        history: Option<&super::MemberBindingHistory>,
        listed: &BTreeSet<AgentIdentity>,
    ) -> Vec<AgentIdentity> {
        let Some(history) = history else {
            return Vec::new();
        };
        let state = self.machine_state_watch_rx.borrow();
        state
            .identity_to_runtime
            .keys()
            .filter(|identity| !state.identity_entry_origins.contains_key(*identity))
            .map(|identity| AgentIdentity::from(identity.0.as_str()))
            .filter(|identity| {
                !listed.contains(identity)
                    && history.last_binding(identity).is_some_and(|binding| {
                        super::identity_entry::legacy_roster_member(binding).any()
                    })
            })
            .collect()
    }

    /// Retire the unlisted legacy member MobMachine answered
    /// `RetireUnadopted` for, at the incarnation it decided on
    /// (`generation`), through the ordinary retirement. A member bound to a
    /// session (placed on a member host) is retired at its delivery scope,
    /// captured now: the scope must still name that incarnation, and the
    /// scoped retirement checks it again in the step that retires the
    /// member. A member bound to no session has no delivery scope: it is
    /// retired at that generation ([`Self::retire_at_generation`]), whose
    /// own step retires the exact incarnation it read, so a respawn seated
    /// after MobMachine's verdict is never retired here. A moved incarnation
    /// is refused retryable, and the next complete apply decides its member
    /// again.
    async fn retire_unadopted_legacy_member(
        &self,
        identity: &AgentIdentity,
        generation: Generation,
    ) -> Result<(), MobError> {
        let bound = self
            .machine_state_watch_rx
            .borrow()
            .member_session_bindings
            .contains_key(&mob_dsl::AgentIdentity::from_domain(identity));
        if bound {
            let scope = self.capture_member_delivery_scope(identity).await?;
            if scope.generation() != generation {
                return Err(MobError::LifecycleOperationPending {
                    intent: format!(
                        "retire unlisted legacy member '{identity}': its incarnation changed \
                         after MobMachine decided its retirement"
                    ),
                });
            }
            return self.retire_at_scope(&scope).await;
        }
        self.retire_at_generation(identity.clone(), generation)
            .await
    }

    /// MobMachine's verdicts for `declarations`, one chunk per actor step,
    /// and what the first step answered of `change`, which it carries (one
    /// step decides it even with no declaration).
    async fn declare_identity_entries(
        &self,
        declarations: Vec<IdentityDeclaration>,
        change: Option<super::identity_change::DeclaredChangeWrite>,
    ) -> Result<
        (
            Vec<DeclarationVerdict>,
            Option<super::identity_change::DeclaredChangeAnswer>,
        ),
        MobError,
    > {
        let chunk_size = self.declared_apply_chunk();
        let mut verdicts = Vec::with_capacity(declarations.len());
        let mut answer = None;
        let mut change = change.map(Box::new);
        let mut declarations = declarations.into_iter().peekable();
        while declarations.peek().is_some() || change.is_some() {
            let chunk: Vec<IdentityDeclaration> = declarations.by_ref().take(chunk_size).collect();
            #[cfg(test)]
            let decided = chunk.len();
            let carried = change.take();
            let step = self
                .send_actor_command(|reply_tx| MobCommand::DeclareIdentityEntries {
                    declarations: chunk,
                    change: carried,
                    reply_tx,
                })
                .await??;
            verdicts.extend(step.verdicts);
            if step.change.is_some() {
                answer = step.change;
            }
            #[cfg(test)]
            record_declared_apply_decision_for_test(self.mob_id(), decided);
        }
        Ok((verdicts, answer))
    }

    /// The identities one step of this mob's declared apply takes:
    /// [`DECLARED_APPLY_CHUNK`], or a test's override for the mob.
    fn declared_apply_chunk(&self) -> usize {
        #[cfg(test)]
        if let Some(size) = DECLARED_APPLY_CHUNK_FOR_TEST
            .lock()
            .ok()
            .and_then(|chunks| chunks.get(self.mob_id()).copied())
        {
            return size.max(1);
        }
        DECLARED_APPLY_CHUNK
    }

    /// The seat a SeatOwed verdict owes: on a first-boot request's session,
    /// on the identity's archived session (a revival), or fresh. A request
    /// for a fresh life lets the archived session record go first. A seat
    /// that resumes a session last built under another role
    /// (`resume_session_role`) declares the migration from that role, which
    /// MobMachine's verdict admitted (the roster declares it), so the
    /// session's next build moves the member to its declared role.
    async fn owed_seat(
        &self,
        entry: &DeclaredEntry,
        request: Option<&FirstBootRequest>,
        archived_session: Option<SessionId>,
        session_memory_only: bool,
        resume_session_role: Option<&ProfileName>,
    ) -> Result<OwedSeat, MobError> {
        let mut spec = entry
            .spec
            .clone()
            .with_entry_custody(!entry.spec.created_custody);
        spec.history_unavailable = None;
        // The role the resumed session was last built under, when it is
        // another than the declared one.
        let moved_from = resume_session_role
            .filter(|role| **role != entry.spec.role_name)
            .cloned();
        let resume = |spec: SpawnMemberSpec, session_id: SessionId| match moved_from.clone() {
            Some(from) => spec.with_resume_bridge_session_id_from_role(session_id, from),
            None => spec.with_resume_bridge_session_id(session_id),
        };
        match request {
            Some(FirstBootRequest::Resume { session_id }) => {
                if let Some(archived) = archived_session.as_ref()
                    && archived != session_id
                {
                    return Err(MobError::WiringError(format!(
                        "'{}' has a first-boot request for session {session_id}, but its \
                         archived session is {archived}: start its fresh life with a Fresh \
                         request, or resume the archived session",
                        spec.identity
                    )));
                }
                Ok(OwedSeat {
                    spec: resume(spec, session_id.clone()),
                    revives: archived_session,
                    fresh_life: false,
                    first_boot_request: true,
                })
            }
            Some(FirstBootRequest::Fresh) => {
                if let Some(archived) = archived_session {
                    self.forget_archived_session(
                        &spec.identity,
                        &archived,
                        mob_dsl::ArchivedSessionForgetReason::FreshLifeRequested,
                    )
                    .await?;
                }
                spec.launch_mode = crate::launch::MemberLaunchMode::Fresh;
                Ok(OwedSeat {
                    spec,
                    revives: None,
                    fresh_life: true,
                    first_boot_request: true,
                })
            }
            None => match archived_session {
                Some(archived) if !session_memory_only => Ok(OwedSeat {
                    spec: resume(spec, archived.clone()),
                    revives: Some(archived),
                    fresh_life: false,
                    first_boot_request: false,
                }),
                _ => {
                    spec.launch_mode = crate::launch::MemberLaunchMode::Fresh;
                    Ok(OwedSeat {
                        spec,
                        revives: None,
                        fresh_life: false,
                        first_boot_request: false,
                    })
                }
            },
        }
    }

    /// Seat the owed seats in chunks and answer each. Returns the fresh
    /// seats owed for revivals whose archived session is gone from the
    /// store: the record is let go (`ForgetArchivedSession`), and each is
    /// seated again on a fresh session with the notice.
    async fn realize_seats(
        &self,
        seats: Vec<OwedSeat>,
        outcome: &mut DeclaredRosterOutcome,
    ) -> Vec<OwedSeat> {
        let mut fresh_after_loss = Vec::new();
        let chunk_size = self.declared_apply_chunk();
        let mut seats = seats.into_iter().peekable();
        while seats.peek().is_some() {
            let chunk: Vec<OwedSeat> = seats.by_ref().take(chunk_size).collect();
            let specs: Vec<SpawnMemberSpec> = chunk.iter().map(|seat| seat.spec.clone()).collect();
            let answers = match self.seat_dormant_members(specs).await {
                Ok(answers) => answers,
                Err(error) => {
                    // The chunk failed as a whole: each of its identities is
                    // answered with the chunk's error.
                    let retryable = apply_error_is_retryable(&error);
                    let error = std::sync::Arc::new(error);
                    for seat in chunk {
                        let shared =
                            MobError::SharedLifecycleFailure(std::sync::Arc::clone(&error));
                        outcome.entries.insert(
                            seat.spec.identity.clone(),
                            if retryable {
                                DeclaredEntryOutcome::Deferred { reason: shared }
                            } else {
                                DeclaredEntryOutcome::Failed { error: shared }
                            },
                        );
                    }
                    continue;
                }
            };
            for (seat, answer) in chunk.into_iter().zip(answers) {
                let identity = seat.spec.identity.clone();
                let history_unavailable = seat.spec.history_unavailable.clone();
                if seat.first_boot_request
                    && matches!(
                        answer,
                        super::DormantSeatOutcome::Seated { .. }
                            | super::DormantSeatOutcome::AlreadySeated { .. }
                            | super::DormantSeatOutcome::Embodied { .. }
                    )
                {
                    outcome
                        .first_boot_requests_carried_out
                        .insert(identity.clone());
                }
                let answer = match answer {
                    super::DormantSeatOutcome::Seated { session_id, .. }
                    | super::DormantSeatOutcome::AlreadySeated { session_id, .. }
                        if seat.fresh_life =>
                    {
                        DeclaredEntryOutcome::FreshLife { session_id }
                    }
                    super::DormantSeatOutcome::Seated { session_id, .. }
                    | super::DormantSeatOutcome::AlreadySeated { session_id, .. } => {
                        DeclaredEntryOutcome::Seated {
                            session_id,
                            history_unavailable,
                        }
                    }
                    super::DormantSeatOutcome::Embodied { session_id, .. } if seat.fresh_life => {
                        DeclaredEntryOutcome::FreshLife { session_id }
                    }
                    super::DormantSeatOutcome::Embodied { session_id, .. } => {
                        DeclaredEntryOutcome::Embodied {
                            session_id,
                            history_unavailable,
                        }
                    }
                    // A revival whose archived session is gone from the store:
                    // the record is let go, and the identity is seated fresh
                    // with the notice. Never for a store that cannot be read
                    // now (that is deferred above).
                    super::DormantSeatOutcome::Refused {
                        error:
                            MobError::SessionUnavailableForResume {
                                session_id,
                                reason: crate::error::SessionResumeUnavailableReason::Absent,
                                ..
                            },
                        ..
                    } if seat.revives.as_ref() == Some(&session_id) => {
                        match self
                            .forget_archived_session(
                                &identity,
                                &session_id,
                                mob_dsl::ArchivedSessionForgetReason::SessionAbsent,
                            )
                            .await
                        {
                            Ok(()) => {
                                let mut spec = seat.spec;
                                spec.launch_mode = crate::launch::MemberLaunchMode::Fresh;
                                spec.history_unavailable =
                                    Some(HistoryUnavailable::new(session_id));
                                // The request (if any) named the lost
                                // session: the fresh seat carries out none.
                                fresh_after_loss.push(OwedSeat {
                                    spec,
                                    revives: None,
                                    fresh_life: false,
                                    first_boot_request: false,
                                });
                                continue;
                            }
                            Err(error) => failure_outcome(error),
                        }
                    }
                    other => failure_outcome(other.into_unseated_error()),
                };
                outcome.entries.insert(identity, answer);
            }
        }
        fresh_after_loss
    }

    /// Let an unseated identity's archived session record go
    /// (`ForgetArchivedSession`).
    pub(super) async fn forget_archived_session(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        reason: mob_dsl::ArchivedSessionForgetReason,
    ) -> Result<(), MobError> {
        self.apply_machine_input_effects(mob_dsl::MobMachineInput::ForgetArchivedSession {
            agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            session_id: mob_dsl::SessionId::from_domain(session_id),
            reason,
        })
        .await
        .map(|_| ())
    }

    /// Whether a member holds `identity` in the published machine state.
    fn seated_now(&self, identity: &AgentIdentity) -> bool {
        super::identity_entry::machine_seats(&self.machine_state_watch_rx.borrow(), identity)
    }

    /// Release the idle member of a kept store-owned identity whose row
    /// records an owed label restamp or a build release. The next delivery
    /// builds from the latest row, including its model and tools.
    /// No successor is seated for a label or a build change: the
    /// member keeps its session, generation and fence, and with them
    /// whatever is bound to its generation, and no seat row is written.
    /// `None` (the identity is kept as it is) when the declaration is not a
    /// store-owned identity's composed spec, its row owes no restamp, or
    /// the member was released or had nothing to release.
    ///
    /// The one trigger is the row's own record, read here in one point
    /// read. An update's commit writes it when the member's last seat row
    /// carries other labels than the updated row, and the update's step
    /// sets the member's roster entry from the row. What a live member was
    /// built with is its session's until its next build, so the release is
    /// what takes a label the row dropped out of a running build. The seat
    /// row is no measure of that build: a row that returns to the labels of
    /// the member's seat row (a label added and removed again) still owes
    /// the release of the build composed in between. So every row that
    /// records the restamp is owed the release, whatever its seat row
    /// carries, and the record is let go only where no build of the member
    /// can predate the row's labels
    /// (`MobHandle::no_build_predates_the_row`). The
    /// journal's seat row follows at the member's next seat, whatever
    /// writes it (a respawn, a runtime-mode or role restamp, a rotation, a
    /// reset), and the row keeps the restamp owed until then: every
    /// declaration of the identity meanwhile (an update of any field, a
    /// retry) releases its idle member again, which costs a build at its
    /// next delivery and nothing else. Nothing else acts on labels: a seat
    /// whose row owes nothing is left as it is, with every label it
    /// carries.
    ///
    /// A member that holds work is answered deferred and is not
    /// interrupted (the release is the idle check): a retry of the update
    /// releases it once it is idle. A member a release does not serve (a
    /// placed one, one wired to a placed member) is kept as it is, and on a
    /// service that keeps no durable sessions the release releases nothing:
    /// such a member stays live on what it was built with, and its row
    /// keeps the record.
    ///
    /// The one member that is seated again is a Broken one
    /// ([`DeclaredEntryOutcome::Restamped`]): its build was refused for
    /// good (for a label its row lacked, say), it serves nothing and holds
    /// no live build a release could let go, and only its next incarnation
    /// is built again. Its successor takes the row's labels on its own
    /// session, as a runtime-mode change's does. That holds for every
    /// Broken member whose row records the owed restamp, whatever broke it
    /// and whichever field the declaration moved: its labels were updated
    /// since its last seat, and its next declaration seats it again.
    async fn release_for_store_owned_build(
        &self,
        entry: &DeclaredEntry,
    ) -> Option<DeclaredEntryOutcome> {
        if !entry.spec.created_custody || !entry.build.carries_member_build() {
            return None;
        }
        let identity = &entry.spec.identity;
        let store = self.identity_member.as_ref()?;
        let (labels, build_release_owed, expected) =
            match super::identity_change::store_owned_seat_row(
                store.as_ref(),
                self.mob_id(),
                identity,
            )
            .await
            {
                Ok(super::identity_change::StoreOwnedSeatRow::Row {
                    labels,
                    label_restamp_owed,
                    build_release_owed,
                    build_release_registration,
                    ..
                }) if label_restamp_owed || build_release_owed => {
                    (labels, build_release_owed, build_release_registration)
                }
                Ok(_) => return None,
                Err(error) => return Some(failure_outcome(error)),
            };
        // MobMachine's fact, read before the release: a Broken member
        // serves nothing, and only its next incarnation is built again.
        // Between the read and the respawn only a host's own respawn of
        // the member could move the fact (a Broken member's wake is
        // refused, and no other declared apply of the mob runs beside this
        // one), and that seats the next incarnation as well.
        let broken = super::identity_entry::machine_holds_broken(
            &self.machine_state_watch_rx.borrow(),
            identity,
        );
        // The release is the idle check (refused, retryable, while the
        // member holds work): a label change never interrupts a turn. It
        // keeps the member's session, generation and fence, and no
        // successor follows it for a member that serves.
        // An edit replay also uses the gated release. Never apply a
        // resting release to a build edit whose release is still owed.
        let release = if build_release_owed {
            self.release_member_for_build_update(identity, expected?)
                .await
        } else {
            self.release_member(identity).await
        };
        let answered = match release {
            Ok(()) if broken && !build_release_owed => self
                .respawn_member(
                    identity.clone(),
                    super::MemberRespawn::new().with_labels(labels),
                )
                .await
                .map(|receipt| {
                    Some(DeclaredEntryOutcome::Restamped {
                        generation: receipt.runtime_id().generation,
                    })
                }),
            Ok(()) => Ok(None),
            Err(error) => Err(error),
        };
        match answered {
            Ok(answer) => answer,
            Err(MobError::UnsupportedForMode { .. }) if !build_release_owed => None,
            Err(error) => Some(failure_outcome(error)),
        }
    }

    /// A seated member's first-boot `Fresh` request: its rotation onto a
    /// fresh session under the declared spec, once it is idle.
    async fn fresh_life_of_seated(&self, entry: &DeclaredEntry) -> DeclaredEntryOutcome {
        if let Err(error) = self.release_member(&entry.spec.identity).await {
            return failure_outcome(error);
        }
        match self
            .rotate_member(
                entry
                    .spec
                    .clone()
                    .with_entry_custody(!entry.spec.created_custody),
            )
            .await
        {
            Ok(session_id) => DeclaredEntryOutcome::FreshLife { session_id },
            Err(error) => failure_outcome(error),
        }
    }

    /// Realize one verdict that needs no seat; `runtime_mode` is the one the
    /// identity was declared with, and `resume_session_role` the role the
    /// session an unseated identity's seat would resume was last built
    /// under.
    async fn realize_verdict(
        &self,
        entry: &DeclaredEntry,
        verdict: mob_dsl::IdentityEntryVerdict,
        runtime_mode: crate::MobRuntimeMode,
        resume_session_role: Option<&ProfileName>,
    ) -> DeclaredEntryOutcome {
        let identity = &entry.spec.identity;
        match verdict {
            // A kept store-owned identity whose row records an owed label
            // restamp has its idle member released, so its next build takes
            // the row's labels. No successor is seated for a label (a
            // Broken member alone is seated again).
            mob_dsl::IdentityEntryVerdict::Kept => self
                .release_for_store_owned_build(entry)
                .await
                .unwrap_or(DeclaredEntryOutcome::Kept),
            mob_dsl::IdentityEntryVerdict::HostedOnFirstUse => {
                DeclaredEntryOutcome::HostedOnFirstUse
            }
            mob_dsl::IdentityEntryVerdict::AwaitHeldCreation => {
                DeclaredEntryOutcome::AwaitingHeldCreation
            }
            mob_dsl::IdentityEntryVerdict::PreparationPending => {
                DeclaredEntryOutcome::PreparationPending
            }
            // A role migration's successor builds under its new role with the
            // spec's build inputs: never from facts only, and the member is
            // not released for it.
            mob_dsl::IdentityEntryVerdict::RoleMigrate if !entry.build.carries_member_build() => {
                DeclaredEntryOutcome::BuildRequired
            }
            mob_dsl::IdentityEntryVerdict::RuntimeModeRestamp
            | mob_dsl::IdentityEntryVerdict::RoleMigrate => {
                // A restamp waits for the member to be idle: the release is
                // the idle check (refused, retryable, while it holds work).
                if let Err(error) = self.release_member(identity).await {
                    return failure_outcome(error);
                }
                let mut request = super::MemberRespawn::new();
                // A role migration carries the spec's build inputs to its
                // successor, whose builds on the kept session apply them; a
                // restamp of the runtime mode builds nothing from the spec.
                if verdict == mob_dsl::IdentityEntryVerdict::RoleMigrate {
                    request = request
                        .with_profile(entry.spec.role_name.clone())
                        .with_build_inputs(super::SeatBuildInputs::of_spec(&entry.spec));
                }
                request = request.with_runtime_mode(runtime_mode);
                // A store-owned identity's restamp seats its row's labels:
                // the update wrote them into the row, and the seat takes
                // them in the same rotation. A roster-owned seat keeps its
                // labels, as the declared apply stores none: the ones its
                // declaration names were set on the member's roster entry
                // in the declaration step
                // ([`DeclaredEntry::declared_labels`]), and the successor
                // is seated with the labels the roster reads, so its seat
                // row carries them.
                if entry.spec.created_custody {
                    request = request.with_labels(entry.spec.labels.clone().unwrap_or_default());
                }
                match self.respawn_member(identity.clone(), request).await {
                    Ok(receipt) => {
                        let generation = receipt.runtime_id().generation;
                        if verdict == mob_dsl::IdentityEntryVerdict::RoleMigrate {
                            DeclaredEntryOutcome::RoleMigrated { generation }
                        } else {
                            DeclaredEntryOutcome::Restamped { generation }
                        }
                    }
                    Err(error) => failure_outcome(error),
                }
            }
            // The rotation builds the next incarnation from the spec: never
            // from facts only, and the member is not released for it.
            mob_dsl::IdentityEntryVerdict::RoleRotate if !entry.build.carries_member_build() => {
                DeclaredEntryOutcome::BuildRequired
            }
            mob_dsl::IdentityEntryVerdict::RoleRotate => {
                if let Err(error) = self.release_member(identity).await {
                    return failure_outcome(error);
                }
                match self
                    .rotate_member(
                        entry
                            .spec
                            .clone()
                            .with_entry_custody(!entry.spec.created_custody),
                    )
                    .await
                {
                    Ok(session_id) => DeclaredEntryOutcome::RoleRotated { session_id },
                    Err(error) => failure_outcome(error),
                }
            }
            mob_dsl::IdentityEntryVerdict::RoleMigrationHeld => {
                // The role of the member that holds the identity, when one
                // does (MobMachine's seat fact). An identity no member holds
                // keeps its last incarnation's role in the machine's
                // incarnation history, but has no member to release.
                let seated_role = {
                    let state = self.machine_state_watch_rx.borrow();
                    if super::identity_entry::machine_seats(&state, identity) {
                        state
                            .member_profile_names
                            .get(&mob_dsl::AgentIdentity::from_domain(identity))
                            .map(|profile| ProfileName::from(profile.as_str()))
                    } else {
                        None
                    }
                };
                let from = match seated_role {
                    Some(role) => {
                        // The held member stops serving under its previous
                        // role once it is idle; a busy one finishes its work
                        // first, and the hold refuses its next wake either
                        // way.
                        match self.release_member(identity).await {
                            Ok(()) | Err(MobError::LifecycleOperationPending { .. }) => {}
                            Err(error) => return failure_outcome(error),
                        }
                        Some(role)
                    }
                    // No member holds the identity: its seat would resume a
                    // session last built under this role.
                    None => resume_session_role.cloned(),
                };
                match from {
                    Some(from) => DeclaredEntryOutcome::RoleMigrationHeld {
                        from,
                        to: entry.spec.role_name.clone(),
                    },
                    None => DeclaredEntryOutcome::Failed {
                        error: MobError::Internal(format!(
                            "'{identity}' is held for its role move but holds no role in the \
                             machine state"
                        )),
                    },
                }
            }
            mob_dsl::IdentityEntryVerdict::LifecycleInFlight => DeclaredEntryOutcome::Deferred {
                reason: MobError::LifecycleOperationPending {
                    intent: format!(
                        "declare '{identity}', whose member's spawn, wake or retirement is in \
                         flight"
                    ),
                },
            },
            mob_dsl::IdentityEntryVerdict::RefusedNameHeldByWorker => {
                DeclaredEntryOutcome::Refused {
                    refusal: DeclaredEntryRefusal::NameHeldByWorker,
                }
            }
            mob_dsl::IdentityEntryVerdict::RefusedHostAdopted => DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::HostAdopted,
            },
            // A store-owned identity's name: the roster's listing of it is a
            // quiet steady state (the store is its owner), not a refusal.
            mob_dsl::IdentityEntryVerdict::RefusedNameOwnedByCreated => {
                DeclaredEntryOutcome::Noted {
                    note: DeclaredEntryNote::OwnedByStore,
                }
            }
            mob_dsl::IdentityEntryVerdict::RefusedNameTombstoned => DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NameTombstoned,
            },
            mob_dsl::IdentityEntryVerdict::RefusedNameUnreadable => DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NameUnreadable,
            },
            // A seat verdict is realized by the seat step, a candidate's
            // refusal is answered with its would-be verdict there too, and a
            // mob that is not running fails the declaration step itself.
            mob_dsl::IdentityEntryVerdict::SeatOwed
            | mob_dsl::IdentityEntryVerdict::RecordOnly
            | mob_dsl::IdentityEntryVerdict::RefusedNonAuthoritative
            | mob_dsl::IdentityEntryVerdict::MobNotRunning => DeclaredEntryOutcome::Failed {
                error: MobError::Internal(format!(
                    "the declared apply realized '{identity}''s verdict {verdict:?} outside its \
                     step"
                )),
            },
        }
    }

    /// Seal a complete roster and retire the member of every Declared entry
    /// the seal marked; answer every entry the seal unlisted.
    async fn seal_declared_roster(
        &self,
        listed: BTreeSet<AgentIdentity>,
        intent_named: BTreeSet<AgentIdentity>,
        outcome: &mut DeclaredRosterOutcome,
    ) -> Result<(), MobError> {
        let answer = self
            .send_actor_command(|reply_tx| MobCommand::SealDeclaredRoster {
                desired: listed,
                intent_named,
                reply_tx,
            })
            .await??;
        match answer.verdict {
            mob_dsl::DeclaredRosterSealVerdict::Sealed => {}
            // A candidate composition unlists nothing: every declared
            // identity was refused already.
            mob_dsl::DeclaredRosterSealVerdict::NonAuthoritative => return Ok(()),
            // The actor answers a mob that is not running with its own
            // invalid transition.
            mob_dsl::DeclaredRosterSealVerdict::MobNotRunning => {
                return Err(MobError::Internal(
                    "the seal of a declared roster answered a mob that is not running".to_string(),
                ));
            }
        }
        for identity in answer.removed {
            outcome
                .unlisted
                .insert(identity, UnlistedEntryOutcome::Removed);
        }
        for identity in answer.marked {
            let answer = match self.retire(identity.clone()).await {
                Ok(()) => UnlistedEntryOutcome::Retired,
                Err(error) => UnlistedEntryOutcome::Failed { error },
            };
            outcome.unlisted.insert(identity, answer);
        }
        Ok(())
    }
}
