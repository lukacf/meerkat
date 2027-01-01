//! Where an identity's record lives, and the only places that depends on it.
//!
//! An identity is one entry of Core's mob, whoever asked for it. Its spec
//! lives in one of two records: the host's roster, which the host declares
//! again at each pass, or its row in the mob's identity store (an identity
//! created at run time, or one a host adopted into the store). Every verb,
//! read, grant, wake and delivery of this runtime serves both alike. Which
//! record holds the spec decides three things only, and this module is the
//! one place that asks ([`IdentityRuntime::spec_record`], from Core's typed
//! identity management):
//!
//! - **which record the spec is read from**: a roster pass registers the
//!   identities the roster lists, and this module registers the others from
//!   their rows ([`IdentityRuntime::register_created_identities`], a door
//!   that names one first, the member build preparer, and
//!   [`IdentityRuntime::register_from_row`] for a change that just
//!   committed); a delivery door and a reset read the row again
//!   ([`IdentityRuntime::admit_at_delivery_door`],
//!   [`IdentityRuntime::adopt_current_spec_locked`]);
//! - **how a seat is requested**: an identity the roster holds is seated
//!   by its declaration, with the build its host composes; an identity its
//!   row holds is never declared. The successor of either on its own
//!   session is Core's own same-session step, seated with the row's record
//!   or with the build the host composes for it
//!   ([`IdentityRuntime::end_incarnation_for_successor_locked`]);
//! - **which names a roster pass acts on**: only the names the roster
//!   declares ([`IdentityRuntime::roster_pass_acts_on`],
//!   [`IdentityRuntime::roster_held`]).
//!
//! The roster half of each goes away once a host's configuration is declared
//! into the identity store: every identity then has a row, and the row's
//! half is the one that stays.
//!
//! The registration of a row's identity keeps the identity's customizer tool
//! dispatcher when the host composes an agent customizer, as a roster
//! identity's does, and Meta's spawn customizer attaches it to every build
//! of a member Core holds as an identity entry, so the first build of a new
//! identity carries the host customizer's tools.
//!
//! A delivery to an identity Core holds no member of is answered from Core's
//! entry of its name ([`IdentityRuntime::unseated_refusal`]): archived,
//! final; awaiting its host's preparation, its held creation or its seat,
//! retryable.
//!
//! [`SessionBridge::created_identity`]: super::super::bridge::SessionBridge::created_identity

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use super::super::bridge::{BridgeError, MemberRuntimeBinding};
use super::super::first_boot_manifest::{FirstBootRow, FirstBootRowState};
use super::super::types::{AgentBuildDraft, AgentIdentity, DurableAgentSpec};
use super::{IdentityEntriesWriteGuard, IdentityEntry, IdentityRuntime, IdentityRuntimeError};

/// What the successor of an identity's member on its own session is seated
/// with ([`IdentityRuntime::end_incarnation_for_successor_locked`]).
enum SuccessorSeat {
    /// The identity's row: its current spec.
    Row(DurableAgentSpec),
    /// The host's roster: the registered spec, and the seat's build the
    /// host composed for the successor.
    Composed(DurableAgentSpec, Box<AgentBuildDraft>),
    /// No one-step successor serves the roster identity's member, for this
    /// reason: it is retired, and its wake's declaration seats the identity
    /// again.
    Retired(Unserved),
}

/// How a member's incarnation ended for its successor
/// ([`IdentityRuntime::end_incarnation_for_successor_locked`]): what the
/// caller hands to its wake.
#[derive(Debug, Default)]
pub(crate) struct EndedForSuccessor {
    /// Core seated the successor in the step that ended the incarnation.
    pub(crate) successor_seated: bool,
    /// The seat's build the host composed for a step that then did not
    /// serve the member, which was retired instead: the wake's declaration
    /// seats the identity again with it, and asks the host for no other.
    pub(crate) composed_seat: Option<Box<AgentBuildDraft>>,
    /// Why a delivery door's floor removal
    /// ([`SuccessorCause::FloorOffAtDelivery`]) left the member as it was:
    /// nothing was asked of Core, nothing was retired, and nothing stays
    /// recorded for the step. `None` for every step that was carried out.
    pub(crate) left: Option<LeftAtDelivery>,
}

/// Why a delivery door's floor removal
/// ([`SuccessorCause::FloorOffAtDelivery`]) left the member as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LeftAtDelivery {
    /// The runtime that hosts the member's session holds work for it (an
    /// accepted input that is queued, held or running, or a current run):
    /// the removal waits for a later delivery.
    HoldsWork,
    /// Whether the member's session holds work cannot be read: the bridge
    /// does not observe it, or the member holds no session.
    WorkUnread,
    /// Core's one-step successor on the member's session cannot take the
    /// floor off, for this cause: the removal would retire the member
    /// before its next seat is made, and a seat that is then refused would
    /// leave the identity without a member.
    NoOneStepSuccessor(String),
}

impl std::fmt::Display for LeftAtDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HoldsWork => f.write_str("the member holds work"),
            Self::WorkUnread => f.write_str("whether the member holds work cannot be read"),
            Self::NoOneStepSuccessor(cause) => write!(
                f,
                "no one-step successor on the member's session takes the floor off ({cause})"
            ),
        }
    }
}

impl EndedForSuccessor {
    /// A delivery door's floor removal that left the member as it was.
    fn left_at_delivery(left: LeftAtDelivery) -> Self {
        Self {
            successor_seated: false,
            composed_seat: None,
            left: Some(left),
        }
    }
}

/// Why no one-step successor serves a roster identity's member, by what a
/// restart between its retirement and its wake does to the mobs its session
/// owns.
enum Unserved {
    /// The session is kept in a store and reads archived until the wake
    /// succeeds: a restart in between ends the mobs it owns.
    StoredSession(String),
    /// The member is placed on another host. Whether a restart in between
    /// ends the mobs its session owns is not established.
    PlacedOnAnotherHost,
    /// No session of the member's is kept in a store, so a restart in
    /// between finds no archived session.
    NoStoredSession(&'static str),
}

impl Unserved {
    /// The cause, as one clause about the member.
    fn cause(&self) -> String {
        match self {
            Self::StoredSession(cause) => cause.clone(),
            Self::PlacedOnAnotherHost => "its member is placed on another host".to_string(),
            Self::NoStoredSession(cause) => (*cause).to_string(),
        }
    }
}

/// Say that a roster identity's member is retired and then woken, with the
/// cause, and no more about a restart in between than holds for that cause
/// (see [`Unserved`]): a warning for a session kept in a store and for a
/// member placed on another host, a debug line otherwise.
fn log_retired_for_successor(
    identity: &AgentIdentity,
    live: &MemberRuntimeBinding,
    step: &'static str,
    unserved: &Unserved,
) {
    match unserved {
        Unserved::StoredSession(cause) => tracing::warn!(
            %identity,
            session_id = ?live.session_id,
            step,
            cause = cause.as_str(),
            "no same-session successor serves the identity's member, so it is retired and \
             then woken: until the wake succeeds its session reads archived, and a restart in \
             between ends the mobs the session owns. Do not stop this process before the \
             identity has woken"
        ),
        Unserved::PlacedOnAnotherHost => tracing::warn!(
            %identity,
            session_id = ?live.session_id,
            step,
            cause = "its member is placed on another host",
            "no same-session successor serves the identity's member, so it is retired and \
             then woken, as in 0.9.14: whether a restart before the wake succeeds ends the \
             mobs its session owns is not established"
        ),
        Unserved::NoStoredSession(cause) => tracing::debug!(
            %identity,
            session_id = ?live.session_id,
            step,
            cause,
            "no same-session successor serves the identity's member, so it is retired and \
             then woken"
        ),
    }
}

/// Which record holds an identity's spec (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecRecord {
    /// The host's roster, declared again at each pass.
    Roster,
    /// The identity's row in the mob's identity store.
    Store,
}

/// Why a member's incarnation is ended for a successor on its own session
/// ([`IdentityRuntime::end_incarnation_for_successor_locked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SuccessorCause {
    /// The respawn verb.
    Respawn,
    /// A reload over a bridge that has no registration reload.
    Reload,
    /// A maintenance rebuild that changes the member's compaction floor to
    /// the one it names (`None` removes it): Core's same-session successor
    /// is seated with it, and where no such successor serves a roster
    /// identity's member, the roster's declaration lowers it into the build
    /// it seats. A floor is taken off again by the same cause with `None`,
    /// whoever asks (the restoring rebuild, the removal after a first
    /// rebuild that failed, the removal a later call finishes): the seat's
    /// build is composed before anything is retired.
    CompactionFloor(Option<std::num::NonZeroU64>),
    /// The removal of a compaction floor that a delivery door asks for
    /// (`IdentityRuntime::try_owed_floor_removal_at_delivery`): as
    /// [`Self::CompactionFloor`] with `None`, but only where the member
    /// holds a seat throughout and holds no work. Core's one-step successor
    /// is asked, for a member that still holds no work once the host has
    /// composed the seat's build. A member that step does not serve, and a
    /// member that would be retired with no build composed, is left as it
    /// is, and so is a member that holds work: the answer says which
    /// ([`EndedForSuccessor::left`]).
    FloorOffAtDelivery,
}

/// Whether `binding` is the member of an identity whose record is its row in
/// the mob's identity store, by Core's typed identity management of its name
/// as the binding's read answered it. Under such a name Core seats the
/// identity's own member only, so the member is the identity's with no mark
/// of an identity-first spawn
/// ([`super::binding_spawned_for_identity`]).
pub(super) fn binding_is_a_rows(binding: &meerkat_mob::MemberBinding) -> bool {
    binding.identity_management() == meerkat_mob::MemberIdentityManagement::CreatedEntry
}

impl IdentityEntriesWriteGuard<'_> {
    /// Replace one roster registration and its declaration note in this write.
    /// Only replacing a created row can remove a profile from the row index.
    pub(super) fn register_roster(
        &mut self,
        spec: DurableAgentSpec,
        bootstrap_generation: u64,
        declaration_refused: Option<bool>,
    ) {
        use std::collections::btree_map::Entry;

        let mut next = IdentityEntry {
            spec,
            bootstrap_generation,
            wake_refusal: None,
            last_delivery_error: None,
            last_reload: None,
            declaration_refused: declaration_refused.unwrap_or_default(),
            created: false,
            roster_listing_superseded: false,
        };
        match self.guard.entry(next.spec.identity.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(next);
            }
            Entry::Occupied(mut slot) => {
                let previous = slot.get_mut();
                let was_created = previous.created;
                next.wake_refusal = previous.wake_refusal.take();
                next.declaration_refused =
                    declaration_refused.unwrap_or(previous.declaration_refused);
                *previous = next;
                if was_created {
                    self.entries
                        .row_profiles
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(slot.key());
                }
            }
        }
    }

    /// This write made, replaced or dropped `identity`'s registration: the
    /// row profiles follow what the table holds for it now.
    pub(super) fn note_registration(&self, identity: &AgentIdentity) {
        let profile = self
            .guard
            .get(identity)
            .filter(|entry| entry.created)
            .map(|entry| entry.spec.profile.clone());
        let mut profiles = self
            .entries
            .row_profiles
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match profile {
            Some(profile) => {
                profiles.insert(identity.clone(), profile);
            }
            None => {
                profiles.remove(identity);
            }
        }
    }
}

impl IdentityRuntime {
    /// Whether the record of the agent the entry `view` names is its row in
    /// the mob's identity store, asked of one of Core's published entries.
    /// The Console's access priming asks it, to read each agent's
    /// attributes from the record that holds them.
    pub(crate) fn entry_record_is_row(view: &meerkat_mob::IdentityEntryView) -> bool {
        view.origin == meerkat_mob::IdentityEntryOrigin::Created
    }

    /// `read` of every registration that was not read from a row (an agent
    /// the host's roster holds), as registered now. No read of Core or of a
    /// record, and nothing is kept.
    pub(crate) async fn roster_registrations<T>(
        &self,
        read: impl Fn(&AgentIdentity, &DurableAgentSpec) -> T,
    ) -> Vec<T> {
        self.entries
            .read()
            .await
            .iter()
            .filter(|(_, entry)| !entry.created)
            .map(|(identity, entry)| read(identity, &entry.spec))
            .collect()
    }

    /// Which record holds `identity`'s spec, from Core's typed identity
    /// management of its name: the host's roster, or its row in the mob's
    /// identity store. An identity a host adopted through an identity intent
    /// row (Core's identity reconciler drives it) is refused, typed, as it
    /// always was: no verb of this runtime acts on it. A row this build
    /// cannot read, or a management kind it does not know, refuses too
    /// (history unavailable): nothing acts on an identity this runtime could
    /// not prove is its own. Without a session bridge there is no Core mob,
    /// and the roster holds every identity.
    pub(crate) async fn spec_record(
        &self,
        identity: &AgentIdentity,
    ) -> Result<SpecRecord, IdentityRuntimeError> {
        if self.bridge.is_none() {
            return Ok(SpecRecord::Roster);
        }
        Self::spec_record_of(self.core_identity_management(identity).await?, identity)
    }

    /// [`Self::spec_record`] of one management answer.
    pub(super) fn spec_record_of(
        management: meerkat_mob::MemberIdentityManagement,
        identity: &AgentIdentity,
    ) -> Result<SpecRecord, IdentityRuntimeError> {
        match management {
            meerkat_mob::MemberIdentityManagement::CommandDriven => Ok(SpecRecord::Roster),
            meerkat_mob::MemberIdentityManagement::CreatedEntry => Ok(SpecRecord::Store),
            meerkat_mob::MemberIdentityManagement::IntentManaged => {
                Err(IdentityRuntimeError::IdentityHostAdopted {
                    identity: identity.clone(),
                })
            }
            // An intent row this build cannot read may declare anything:
            // never act on it until it reads.
            meerkat_mob::MemberIdentityManagement::IntentUnreadable => {
                Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                    identity: identity.clone(),
                    detail: "Core holds an identity intent row for the identity that this \
                             build cannot read"
                        .to_string(),
                })
            }
            // A management kind this build does not know: never act on it.
            _ => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: "Core reports an identity management kind this build does not know"
                    .to_string(),
            }),
        }
    }

    /// Whether a roster pass may change `identity`'s Core member: only an
    /// identity the roster holds. A pass never retires, moves or unlists an
    /// identity whose record is its row, nor one a host adopted, nor one
    /// whose management Core cannot read.
    pub(super) async fn roster_pass_acts_on(
        &self,
        identity: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        if self.bridge.is_none() {
            return Ok(false);
        }
        Ok(matches!(
            self.spec_record(identity).await,
            Ok(SpecRecord::Roster)
        ))
    }

    /// Whether an identity holds `name` through its row in the mob's
    /// identity store, seated or not: a roster add of the name adds nothing.
    /// A removed identity's name is no such entry, and Core answers it
    /// itself. Without a session bridge, and over one that cannot read
    /// Core's entries (it serves no identity that has a row), no row holds a
    /// name.
    pub(super) async fn row_holds_name(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Ok(false);
        };
        match bridge.identity_entry(name).await {
            Ok(entry) => Ok(entry.is_created_entry()),
            Err(BridgeError::Unsupported { .. }) => Ok(false),
            Err(error) => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: name.clone(),
                detail: format!("reading Core's entry of the name: {error}"),
            }),
        }
    }

    /// Of `names`, the identities the roster holds: the names a roster pass
    /// acts on. One read of Core's member history serves them all; when it
    /// does not read, every name is answered, and Core decides each (its
    /// declared apply never unlists an identity whose record is its row).
    pub(super) async fn roster_held(&self, names: Vec<AgentIdentity>) -> Vec<AgentIdentity> {
        if names.is_empty() {
            return names;
        }
        let Ok(Some(history)) = self.core_view_history().await else {
            return names;
        };
        names
            .into_iter()
            .filter(|identity| {
                history.identity_management(&crate::member_comms_id::roster_member_id_for_identity(
                    identity.as_str(),
                )) == meerkat_mob::MemberIdentityManagement::CommandDriven
            })
            .collect()
    }

    /// Read `identity`'s spec again from the record that holds it, before a
    /// fresh life is seated with it, while the caller holds the identity's
    /// lifecycle lock: the host's roster (through the roster provider the
    /// runtime was given), or the identity's row.
    pub(super) async fn adopt_current_spec_locked(
        &self,
        identity: &AgentIdentity,
    ) -> Result<(), IdentityRuntimeError> {
        match self.spec_record(identity).await? {
            SpecRecord::Roster => self.adopt_current_roster_spec_for_reset(identity).await,
            SpecRecord::Store => self.adopt_row_spec_locked(identity).await.map(|_| ()),
        }
    }

    /// Register `identity` again from its row, while the caller holds its
    /// lifecycle lock, and answer the row's spec; the registered spec when
    /// the bridge cannot read rows. A row Core no longer holds refuses: the
    /// identity was removed meanwhile.
    async fn adopt_row_spec_locked(
        &self,
        identity: &AgentIdentity,
    ) -> Result<DurableAgentSpec, IdentityRuntimeError> {
        let bridge = self.core_bridge(identity)?;
        match bridge.created_identity(identity).await {
            Ok(Some(spec)) => {
                self.register_created_locked(spec.clone()).await;
                Ok(spec)
            }
            Ok(None) => Err(IdentityRuntimeError::UnknownIdentity(identity.clone())),
            Err(BridgeError::Unsupported { .. }) => self
                .entries
                .read()
                .await
                .get(identity)
                .map(|entry| entry.spec.clone())
                .ok_or_else(|| IdentityRuntimeError::UnknownIdentity(identity.clone())),
            Err(error) => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: format!("reading the identity's row in the mob's identity store: {error}"),
            }),
        }
    }

    /// End `identity`'s live incarnation `live` so that its successor runs
    /// on the same session at the next generation, while the caller holds
    /// the identity's lifecycle lock; the caller's wake then materializes the
    /// successor. The one place a respawn, a reload's fallback and a
    /// maintenance rebuild ask for a seat. Core replaces the incarnation by
    /// its successor in one step
    /// ([`super::super::bridge::SessionBridge::respawn_member_on_own_session`]),
    /// with the compaction floor a maintenance rebuild names: the identity
    /// is never without a member, and its session is never archived, so a
    /// wake that fails, or a process that ends before it, leaves the
    /// identity seated on the session it had, with everything that session
    /// owns. By the record that holds the identity's spec:
    ///
    /// - the identity's row: no declaration seats such an identity, so the
    ///   successor is seated with the row's current profile, runtime mode
    ///   and labels, and each of its builds composes the host's build;
    /// - the host's roster: the host composes the seat's build first (its
    ///   `customize_build` of the registered spec, whose tools are
    ///   published and whose `after_create` the lifecycle projection tells
    ///   of the successor's seat), and the successor is seated with it: its
    ///   labels and overrides, and for a session no build created yet its
    ///   build inputs, as the declaration of an unseated identity seats it.
    ///   A build the host refuses refuses the step before Core is asked:
    ///   nothing has changed. The wake's declaration then keeps the seat.
    ///   The build's tools are published while the incarnation it replaces
    ///   is still live: a step Core refuses before it starts (another
    ///   lifecycle operation of the member is pending) retires nothing and
    ///   leaves the member with those tools.
    ///
    /// A roster identity's member that no one-step successor serves is
    /// retired instead, and the wake's declaration seats the identity again
    /// on its archived session, composing its build there: a member placed
    /// on another host, one with no session, and one whose session does not
    /// outlive it (or whose bridge cannot say). A member Core's step refuses
    /// as unsupported once its seat was composed is retired too, and that
    /// declaration seats the identity again with the build already composed
    /// ([`EndedForSuccessor::composed_seat`]): the host is asked for the
    /// seat once, as for every other respawn.
    ///
    /// Either way what the retirement owes is recorded before Core is asked,
    /// as a reload's: a successor on the same session owes no side effect.
    /// `step` names the caller's step in a failure. The answer says whether
    /// Core seated the successor already: the caller hands it to its wake
    /// (`EmbodimentOverrides::successor_seated` and `composed_seat`), which
    /// announces the successor as the wake that seats a retired identity's
    /// does.
    pub(super) async fn end_incarnation_for_successor_locked(
        &self,
        identity: &AgentIdentity,
        live: &MemberRuntimeBinding,
        cause: SuccessorCause,
        step: &'static str,
    ) -> Result<EndedForSuccessor, IdentityRuntimeError> {
        let bridge = self.core_bridge(identity)?;
        let at_delivery = matches!(cause, SuccessorCause::FloorOffAtDelivery);
        let seat = match self.spec_record(identity).await? {
            SpecRecord::Store => SuccessorSeat::Row(self.adopt_row_spec_locked(identity).await?),
            SpecRecord::Roster => self.roster_successor_seat_locked(identity, live).await?,
        };
        if at_delivery {
            // A delivery door retires nobody: a member no one-step successor
            // serves keeps its seat, and no build was composed for it.
            if let SuccessorSeat::Retired(unserved) = &seat {
                return Ok(EndedForSuccessor::left_at_delivery(
                    LeftAtDelivery::NoOneStepSuccessor(unserved.cause()),
                ));
            }
            // The member's work, read again now that the host has composed
            // the seat's build and before anything is recorded or asked of
            // Core: the step ends a run in flight, and a delivery asked for
            // none of that. A member left here keeps its seat and its
            // session; what the compose did stays done, as for a step Core
            // refuses: the composed build's customizer tools are published
            // to the identity's dispatcher.
            if let Some(left) = self.work_holding_a_floor_removal(identity, live).await {
                self.forget_lifecycle_build(identity);
                return Ok(EndedForSuccessor::left_at_delivery(left));
            }
        }
        let prepared = match self
            .prepare_lifecycle_retirement(
                identity,
                crate::runtime::LifecycleEffectVerb::Reload,
                None,
            )
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                self.forget_lifecycle_build(identity);
                return Err(error);
            }
        };
        // The compaction floor change the successor's seat carries, when the
        // cause is one.
        let floor_change = match cause {
            SuccessorCause::CompactionFloor(floor) => Some(floor),
            SuccessorCause::FloorOffAtDelivery => Some(None),
            SuccessorCause::Respawn | SuccessorCause::Reload => None,
        };
        let seated = EndedForSuccessor {
            successor_seated: true,
            composed_seat: None,
            left: None,
        };
        let (ended, answer) = match seat {
            SuccessorSeat::Row(spec) => {
                let ended = bridge
                    .respawn_member_on_own_session(identity, &spec, None, floor_change)
                    .await;
                if at_delivery
                    && let Err(
                        error @ (BridgeError::Unsupported { .. }
                        | BridgeError::UnsupportedForMode { .. }),
                    ) = &ended
                {
                    // Core's step does not serve the member, and nothing
                    // started: what was recorded for it is taken back, and
                    // the removal is left to the verb.
                    let left = LeftAtDelivery::NoOneStepSuccessor(error.to_string());
                    self.abandon_lifecycle_retirement(prepared).await;
                    return Ok(EndedForSuccessor::left_at_delivery(left));
                }
                (ended, seated)
            }
            SuccessorSeat::Composed(spec, draft) => {
                match bridge
                    .respawn_member_on_own_session(identity, &spec, Some(&draft), floor_change)
                    .await
                {
                    // A delivery door retires nobody. Core's step does not
                    // serve this member, and nothing started: the build the
                    // host composed is dropped, what was recorded for the
                    // step is taken back, and the member keeps its seat.
                    Err(
                        error @ (BridgeError::Unsupported { .. }
                        | BridgeError::UnsupportedForMode { .. }),
                    ) if at_delivery => {
                        self.forget_lifecycle_build(identity);
                        self.abandon_lifecycle_retirement(prepared).await;
                        return Ok(EndedForSuccessor::left_at_delivery(
                            LeftAtDelivery::NoOneStepSuccessor(error.to_string()),
                        ));
                    }
                    // Core's step does not serve this member, and nothing
                    // started: the member is retired, and the wake's
                    // declaration seats the identity again with the build
                    // composed for the step. That build stays noted for the
                    // `after_create` of the seat the declaration makes.
                    Err(
                        error @ (BridgeError::Unsupported { .. }
                        | BridgeError::UnsupportedForMode { .. }),
                    ) => {
                        // The step is asked only for a session the store
                        // keeps.
                        log_retired_for_successor(
                            identity,
                            live,
                            step,
                            &Unserved::StoredSession(error.to_string()),
                        );
                        let retired = bridge.retire_member(&live.agent_runtime_id).await;
                        if retired.is_err() {
                            self.forget_lifecycle_build(identity);
                        }
                        (
                            retired,
                            EndedForSuccessor {
                                successor_seated: false,
                                composed_seat: Some(draft),
                                left: None,
                            },
                        )
                    }
                    ended => {
                        // The composed build is the one the successor's
                        // seat's `after_create` reports.
                        match (&ended, live.session_id.as_ref()) {
                            (Ok(()), Some(session)) => self.bind_lifecycle_build(identity, session),
                            _ => self.forget_lifecycle_build(identity),
                        }
                        (ended, seated)
                    }
                }
            }
            SuccessorSeat::Retired(unserved) => {
                log_retired_for_successor(identity, live, step, &unserved);
                (
                    bridge.retire_member(&live.agent_runtime_id).await,
                    EndedForSuccessor::default(),
                )
            }
        };
        if let Err(error) = ended {
            // A step Core refused before any of it started retired nothing:
            // what was recorded for it is taken back, and the refusal is
            // retryable.
            if let BridgeError::RotationRefused { detail, .. } = &error {
                self.abandon_lifecycle_retirement(prepared).await;
                return Err(IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: live.session_id.clone(),
                    detail: format!(
                        "Core refused the {step} before any of it started, and nothing was \
                         retired; ask again once the member's other lifecycle operation has \
                         ended ({detail})"
                    ),
                });
            }
            return Err(IdentityRuntimeError::Internal(format!(
                "bridge {step}: {error}"
            )));
        }
        self.settle_lifecycle_retirement(prepared).await;
        // Seated already by Core's one step, or seated by the caller's wake
        // (a retired roster identity's): the caller tells its wake which.
        Ok(answer)
    }

    /// What the successor of roster identity `identity`'s live member
    /// `live` is seated with, while the caller holds the identity's
    /// lifecycle lock: the seat's build its host composes now
    /// ([`Self::compose_declared_build`], as the declaration of an unseated
    /// identity composes it), or why no one-step successor serves the
    /// member. A build the host refuses is the caller's refusal: Core was
    /// asked for nothing.
    async fn roster_successor_seat_locked(
        &self,
        identity: &AgentIdentity,
        live: &MemberRuntimeBinding,
    ) -> Result<SuccessorSeat, IdentityRuntimeError> {
        let spec = self
            .entries
            .read()
            .await
            .get(identity)
            .map(|entry| entry.spec.clone())
            .ok_or_else(|| IdentityRuntimeError::UnknownIdentity(identity.clone()))?;
        if spec.placement.is_some() {
            return Ok(SuccessorSeat::Retired(Unserved::PlacedOnAnotherHost));
        }
        let Some(session_id) = live.session_id.as_ref() else {
            return Ok(SuccessorSeat::Retired(Unserved::NoStoredSession(
                "its member holds no session",
            )));
        };
        match self
            .core_bridge(identity)?
            .session_outlives_member(session_id)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                return Ok(SuccessorSeat::Retired(Unserved::NoStoredSession(
                    "its session is kept in memory only",
                )));
            }
            // A bridge that cannot say is read as one whose store keeps the
            // session.
            Err(error) => {
                return Ok(SuccessorSeat::Retired(Unserved::StoredSession(format!(
                    "its session bridge does not say whether the session outlives its member \
                     ({error})"
                ))));
            }
        }
        let installed = self.installed_agent_customizer().await;
        let peers = self.entries.read().await.keys().cloned().collect();
        let managed_edges = self.desired_peer_edges.read().await.clone();
        let draft = self
            .compose_declared_build(&spec, installed.as_deref(), peers, managed_edges)
            .await?;
        Ok(SuccessorSeat::Composed(spec, Box::new(draft)))
    }

    /// Why a delivery door's floor removal leaves `live` as it is on
    /// account of its work, if it does: the runtime that hosts its session
    /// holds work for it
    /// ([`super::super::bridge::SessionBridge::member_session_holds_work`]),
    /// or that cannot be read (a bridge that does not observe it, a member
    /// that holds no session, a runtime with no bridge). `None` for a
    /// member whose session holds no work at the moment of the read. A
    /// missing read is never taken for "no work".
    pub(super) async fn work_holding_a_floor_removal(
        &self,
        identity: &AgentIdentity,
        live: &MemberRuntimeBinding,
    ) -> Option<LeftAtDelivery> {
        let Some(session_id) = live.session_id.as_ref() else {
            return Some(LeftAtDelivery::WorkUnread);
        };
        let Ok(bridge) = self.core_bridge(identity) else {
            return Some(LeftAtDelivery::WorkUnread);
        };
        match bridge.member_session_holds_work(session_id).await {
            Some(false) => None,
            Some(true) => Some(LeftAtDelivery::HoldsWork),
            None => Some(LeftAtDelivery::WorkUnread),
        }
    }

    /// The roster pass's step for the identities whose record is their row:
    /// each one Core holds that `roster` does not list and this runtime has
    /// not registered from its row yet is registered now, with the spec its
    /// row holds, and the registration of one Core no longer holds is
    /// forgotten. The names come from Core's identity entry pages (the
    /// machine state its actor published: no store read), and a row is read
    /// only for a name not registered yet, so a pass over identities this
    /// runtime serves already reads no row; a row Core changed since is read
    /// again at the identity's delivery door, or when its change says so
    /// ([`Self::register_from_row`]). A read that fails registers and
    /// forgets nothing (the next pass reads again, and a door registers one
    /// on demand); over a bridge that cannot read them nothing is
    /// registered.
    ///
    /// Answers the specs of the identities this runtime serves from their
    /// rows: the pass tracks them beside the roster's. A row is its
    /// identity's one owner, also while the host's roster still lists its
    /// name (a host adopted it into the store): such a name is registered
    /// from its row, replacing a registration the roster made.
    pub(super) async fn register_created_identities(&self) -> Vec<DurableAgentSpec> {
        if let Some(bridge) = self.bridge.clone() {
            match bridge.created_identity_names().await {
                Ok(names) => {
                    let held = names.iter().cloned().collect::<BTreeSet<_>>();
                    // The names not registered from their rows yet, each
                    // with whether the roster registered it.
                    let unregistered = {
                        let entries = self.entries.read().await;
                        names
                            .into_iter()
                            .filter_map(|name| {
                                match entries.get(&name).map(|entry| entry.created) {
                                    Some(true) => None,
                                    registered => Some((name, registered.is_some())),
                                }
                            })
                            .collect::<Vec<_>>()
                    };
                    if !unregistered.is_empty() {
                        let asked = unregistered
                            .iter()
                            .map(|(name, _)| name.clone())
                            .collect::<Vec<_>>();
                        // Their rows in one read, in pages: a cold start
                        // makes no store read per identity.
                        match bridge.created_identities_of(&asked).await {
                            Ok(mut rows) => {
                                for (name, registered_by_roster) in unregistered {
                                    let Some(spec) = rows.remove(&name) else {
                                        continue;
                                    };
                                    if registered_by_roster {
                                        // The roster's registration of a
                                        // name a row holds gives way to the
                                        // row's.
                                        let lifecycle_lock = self.lifecycle_lock_for(&name).await;
                                        let _lifecycle_guard = lifecycle_lock.lock().await;
                                        self.register_created_locked(spec).await;
                                    } else {
                                        // A name not registered yet waits on
                                        // no lock: nothing is replaced.
                                        self.register_created_if_absent(spec).await;
                                    }
                                }
                            }
                            Err(BridgeError::Unsupported { .. }) => {}
                            Err(error) => tracing::warn!(
                                %error,
                                "the roster pass could not read the rows of the identities it \
                                 has not registered yet; the next pass, or a door that names \
                                 one, registers it"
                            ),
                        }
                    }
                    let stale = self
                        .entries
                        .read()
                        .await
                        .iter()
                        .filter(|(identity, entry)| entry.created && !held.contains(*identity))
                        .map(|(identity, _)| identity.clone())
                        .collect::<Vec<_>>();
                    for identity in stale {
                        self.forget_created_registration(&identity).await;
                    }
                }
                Err(BridgeError::Unsupported { .. }) => {}
                Err(error) => tracing::warn!(
                    %error,
                    "the roster pass could not read the identities whose record is their row; \
                     it registers none this time, and a door registers one on demand"
                ),
            }
        }
        self.row_registered_specs().await
    }

    /// The specs of the identities this runtime serves from their rows, as
    /// registered: no read of Core or of a row.
    pub(super) async fn row_registered_specs(&self) -> Vec<DurableAgentSpec> {
        self.entries
            .read()
            .await
            .values()
            .filter(|entry| entry.created)
            .map(|entry| entry.spec.clone())
            .collect()
    }

    /// The agents this runtime serves from their rows, each with its row's
    /// profile while it is a member of the mob: Core holds its name as a
    /// created entry that is not archived, and the profile is one of the
    /// mob definition's. `None` for an archived agent, for a name Core no
    /// longer holds as such an entry (removed since, whatever this runtime
    /// still has registered), for a profile the definition does not have,
    /// and for an entry Core did not answer; every agent reads `None`
    /// without a mob handle.
    ///
    /// For a caller that cannot wait (the memory steward's mob context): it
    /// reads the profiles kept beside the registrations and the machine
    /// state Core's actor last published. No row is read, no command is
    /// sent, and no member is built, woken or loaded.
    pub(crate) fn row_registered_members(
        &self,
    ) -> BTreeMap<AgentIdentity, Option<meerkat_mob::ProfileName>> {
        let handle = self.family_mob_handle();
        self.entries
            .row_profiles()
            .into_iter()
            .map(|(identity, profile)| {
                let member = handle.as_ref().is_some_and(|handle| {
                    handle.definition().profiles.contains_key(&profile)
                        && matches!(
                            handle.identity_entry(
                                &crate::member_comms_id::roster_member_id_for_identity(
                                    identity.as_str(),
                                ),
                            ),
                            Ok(meerkat_mob::IdentityEntryRead::Entry(entry))
                                if entry.origin == meerkat_mob::IdentityEntryOrigin::Created
                                    && entry.standing
                                        != meerkat_mob::EntryStanding::Unseated(
                                            meerkat_mob::UnseatedEntryCause::Archived,
                                        )
                        )
                });
                (identity, member.then_some(profile))
            })
            .collect()
    }

    /// Test only: whether the profiles kept beside the table are exactly
    /// the profiles of the registrations made from rows.
    #[cfg(test)]
    pub(crate) async fn row_profiles_in_step(&self) -> bool {
        let table = self.entries.read().await;
        let profiles = self.entries.row_profiles();
        table
            .iter()
            .filter(|(_, entry)| entry.created)
            .map(|(identity, entry)| (identity, &entry.spec.profile))
            .eq(profiles.iter())
    }

    /// `roster` without the identities this runtime serves from their rows:
    /// a row is its identity's one owner, also while the host's roster
    /// still lists its name, so a pass neither registers nor declares the
    /// roster's listing of it. Return the omitted names from the same table
    /// read, so the pass need not search the kept roster for each name.
    /// No read of Core or of a row.
    ///
    /// The listing it leaves out is not silent. Each registration it is
    /// left out for is marked
    /// ([`IdentityEntry::roster_listing_superseded`], which the identity's
    /// status carries), the mark of one `roster` no longer lists is
    /// cleared, and each name is logged once per process
    /// ([`Self::first_note_of_superseded_listing`]).
    pub(super) async fn roster_without_row_identities<'a>(
        &self,
        roster: &'a [DurableAgentSpec],
    ) -> (Cow<'a, [DurableAgentSpec]>, BTreeSet<AgentIdentity>) {
        let listed = roster
            .iter()
            .map(|spec| &spec.identity)
            .collect::<BTreeSet<_>>();
        let (superseded, marks_change) = {
            let entries = self.entries.read().await;
            let mut superseded = Vec::new();
            let mut marks_change = false;
            for (identity, entry) in entries.iter().filter(|(_, entry)| entry.created) {
                let is_listed = listed.contains(&identity);
                if is_listed {
                    superseded.push(identity.clone());
                }
                marks_change |= entry.roster_listing_superseded != is_listed;
            }
            (superseded, marks_change)
        };
        if marks_change {
            // Taken only when a mark changes: releasing the table's write
            // lock wakes its waiters.
            let mut entries = self.entries.write().await;
            for (identity, entry) in entries.iter_mut().filter(|(_, entry)| entry.created) {
                entry.roster_listing_superseded = listed.contains(&identity);
            }
        }
        for identity in &superseded {
            if self.first_note_of_superseded_listing(identity) {
                tracing::warn!(
                    %identity,
                    "the host's roster lists a name whose agent is served from its record in \
                     the mob's identity store: the roster's entry for it is not applied. Change \
                     the agent through the identity methods, or remove the entry from the roster"
                );
            }
        }
        // The omitted names capture the decision from the original table
        // read, even if a registration changed before the marks were set.
        // Only a roster with an omitted listing needs a filtered copy.
        let superseded = superseded.into_iter().collect::<BTreeSet<_>>();
        let kept = if superseded.is_empty() {
            Cow::Borrowed(roster)
        } else {
            Cow::Owned(
                roster
                    .iter()
                    .filter(|spec| !superseded.contains(&spec.identity))
                    .cloned()
                    .collect(),
            )
        };
        (kept, superseded)
    }

    /// Whether this is the first time this process says that the roster's
    /// listing of `identity` is not applied: the name is recorded, so every
    /// later ask answers `false` and the log names it once.
    pub(super) fn first_note_of_superseded_listing(&self, identity: &AgentIdentity) -> bool {
        self.roster_listings_noted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(identity.clone())
    }

    /// Whether the host's roster lists `identity`'s name while the identity
    /// is served from its record in the mob's identity store, as the roster
    /// was last read ([`IdentityEntry::roster_listing_superseded`]): what
    /// its status carries as `roster_listing_superseded`. `false` for every
    /// other identity, and for a name this runtime does not serve. No read
    /// of Core or of a row. The identity family's reads answer it beside the
    /// agent's record.
    pub(crate) async fn roster_listing_superseded(&self, identity: &AgentIdentity) -> bool {
        self.entries
            .read()
            .await
            .get(identity)
            .is_some_and(|entry| entry.created && entry.roster_listing_superseded)
    }

    /// [`Self::register_created_identities`], answering the identities a
    /// roster pass tracks beside the roster's: every one it serves from its
    /// row but an archived one, which keeps no member until its unarchive
    /// (read from Core's entry of its name: the machine state its actor
    /// published).
    pub(super) async fn tracked_row_identities(&self) -> Vec<DurableAgentSpec> {
        let mut tracked = Vec::new();
        for spec in self.register_created_identities().await {
            let archived = matches!(
                self.core_entry_of_name(&spec.identity).await,
                Ok(Some(entry))
                    if entry.member.is_none()
                        && entry.unseated == Some(meerkat_mob::UnseatedEntryCause::Archived)
            );
            if !archived {
                tracked.push(spec);
            }
        }
        Box::pin(self.carry_out_fresh_rows(&tracked)).await;
        tracked
    }

    /// The roster pass's carry-out of the `Fresh` rows the offline identity
    /// reset left for the identities whose record is their row (`tracked`,
    /// registered a moment ago): the roster's declaration carries such a row
    /// out for an identity the roster lists, and no roster lists these. Each
    /// is carried out under its identity's lifecycle lock
    /// ([`Self::carry_out_fresh_row_locked`]); one that fails keeps its row
    /// for the next pass or the identity's next door, and is logged. The
    /// manifest is rewritten once, after the locks are released.
    async fn carry_out_fresh_rows(&self, tracked: &[DurableAgentSpec]) {
        if tracked.is_empty() || self.load_first_boot_manifest().await.is_err() {
            // An unreadable manifest refuses the roster's declaration, typed.
            return;
        }
        let rows = self.pending_first_boot_rows_snapshot();
        let mut settled = false;
        for spec in tracked {
            let identity = &spec.identity;
            if !rows.contains_key(identity) {
                continue;
            }
            let lifecycle_lock = self.lifecycle_lock_for(identity).await;
            let _lifecycle_guard = lifecycle_lock.lock().await;
            match self.carry_out_fresh_row_locked(identity).await {
                Ok(carried_out) => settled |= carried_out,
                Err(error) => tracing::warn!(
                    %identity,
                    %error,
                    "the fresh life an offline reset left owed was not started; its row stays \
                     for the next roster pass or the identity's next delivery"
                ),
            }
        }
        if settled {
            self.finish_declaration(&[], true).await;
        }
    }

    /// Carry out the `Fresh` row the offline identity reset left pending for
    /// `identity`, whose record is its row in the mob's identity store,
    /// while the caller holds the identity's lifecycle lock: the fresh life
    /// the running gateway's reset gives it. Core rotates its member onto a
    /// fresh session, seated from its row's current spec; nothing is built
    /// or woken, and its name and row stay. A row Core's history shows
    /// carried out already (the process ended before the manifest was
    /// rewritten) is settled. `Ok(true)` when the row is settled in memory:
    /// the caller rewrites the manifest. An identity the roster holds, a row
    /// of another kind, a row Core's history contradicts and a candidate
    /// launch are left to the roster's declaration, which answers them.
    pub(super) async fn carry_out_fresh_row_locked(
        &self,
        identity: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        let Some(row) = self.pending_first_boot_row_snapshot(identity) else {
            return Ok(false);
        };
        if !matches!(row, FirstBootRow::Fresh { .. })
            || self.is_candidate_launch()
            || self.spec_record(identity).await? != SpecRecord::Store
        {
            return Ok(false);
        }
        let history = self
            .core_bridge(identity)?
            .member_binding_history()
            .await
            .map_err(|error| IdentityRuntimeError::MemberHistoryUnavailable {
                detail: format!(
                    "reading Core's member history to carry out a first-boot row: {error}"
                ),
            })?;
        match row.state_in(&history) {
            FirstBootRowState::Contradicted { .. } => return Ok(false),
            FirstBootRowState::Done => {}
            FirstBootRowState::ToDo => {
                self.adopt_current_spec_locked(identity).await?;
                let last = self.core_last_binding(identity).await?;
                // The fresh life's future is held behind a pointer: the pass
                // and the doors that reach this step nest it no deeper.
                Box::pin(self.start_fresh_life_locked(
                    identity,
                    &mut self.foreground_cancel.subscribe(),
                    super::FreshLife::Reset,
                    last,
                ))
                .await?;
            }
        }
        self.settle_first_boot_row_in_memory(identity);
        Ok(true)
    }

    /// The registration follows `name`'s row after a change of it committed
    /// in Core (a create, an update, an unarchive, an adoption into the
    /// store, an archive, a removal): a row this runtime has not registered
    /// is registered now, with its customizer tool dispatcher, so the
    /// member's next build carries the host customizer's tools; a row that
    /// changed is registered again; a name the host's roster registered
    /// that a row holds now (an adoption) is registered from its row, which
    /// is its one owner from then on; and the registration of a row Core no
    /// longer holds is forgotten. `Ok(true)` when the runtime serves the
    /// name afterwards, `Ok(false)` when it does not (the change removed the
    /// identity, or Core holds the name for no identity). It reads one row,
    /// sends Core no command and wakes nothing. The change path calls it
    /// once the change committed.
    ///
    /// The caller must NOT hold the identity's lifecycle lock: a row that
    /// changed or left is registered or forgotten under that lock, which is
    /// not reentrant.
    pub(crate) async fn register_from_row(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        // An archive or a removal ended the identity's member, a step Core
        // journaled: the projection of its side effects reads it now, not
        // at its next sweep. Any other change journals none, and the wake
        // costs one empty page read.
        self.kick_lifecycle_projection();
        let registered_by_roster = self
            .entries
            .read()
            .await
            .get(name)
            .is_some_and(|entry| !entry.created);
        let followed = if registered_by_roster && self.row_holds_name(name).await? {
            self.refresh_created_registration(name).await
        } else {
            self.admit_at_delivery_door(name).await
        };
        match followed {
            // Core holds the name for no identity this runtime serves (the
            // change removed it): the registration is gone, as asked.
            Err(IdentityRuntimeError::UnknownIdentity(_)) => Ok(false),
            Ok(true) => {
                // A change of an agent is a use of it: one this process has
                // not compared yet has its instructions compared now.
                self.append_owed_instructions_before_delivery(name).await;
                Ok(true)
            }
            followed => followed,
        }
    }

    /// Whether a door to `name` is the door of an identity this runtime
    /// serves: `Ok(true)` when `name` is registered, or when Core holds it as
    /// an identity whose record is its row, which is registered now from
    /// that row; `Ok(false)` when Core holds the name for no identity (it is
    /// a member of the mob's raw plane, if anything), and without a session
    /// bridge; and the door's typed refusal of a name Core holds for an
    /// identity this runtime does not serve
    /// ([`IdentityRuntime::unregistered_entry_refusal`]). A read Core could
    /// not serve refuses, retryable, never read as "no identity's". It takes
    /// no lifecycle lock, so a caller holding one may ask.
    pub(crate) async fn admit_unregistered_name(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        if self.contains(name).await {
            return Ok(true);
        }
        let Some(entry) = self.core_entry_of_name(name).await? else {
            return Ok(false);
        };
        if entry.is_created_entry() {
            return self.register_created_entry(name).await;
        }
        match self.unregistered_entry_refusal(name, &entry).await {
            Some(refusal) => Err(refusal),
            None => Ok(false),
        }
    }

    /// [`Self::admit_unregistered_name`] for a delivery door (a send, a
    /// dispatch, a governed input), which delivers under the registered row:
    /// the registration of an identity whose record is its row is read again
    /// from that row (one store read, no actor command). A row Core changed
    /// since (an update of its addressability, labels, profile or context)
    /// is registered now, and the registration of one Core no longer holds
    /// (removed since) is forgotten, the name then answered as one this
    /// runtime has not registered. A read Core could not serve refuses,
    /// retryable. The caller holds no lifecycle lock: a changed row is
    /// registered under the identity's.
    pub(crate) async fn admit_at_delivery_door(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        let created = self
            .entries
            .read()
            .await
            .get(name)
            .map(|entry| entry.created);
        match created {
            Some(true) => self.refresh_created_registration(name).await,
            Some(false) => Ok(true),
            // Registered now, from its row. Its instructions are not
            // compared here: this funnel also serves reads. A delivery or a
            // change compares an agent this process has not compared yet
            // (`append_owed_instructions_before_delivery`).
            None => self.admit_unregistered_name(name).await,
        }
    }

    /// Read the row of `name`, registered from its row, again: see
    /// [`Self::admit_at_delivery_door`].
    async fn refresh_created_registration(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        let bridge = self.core_bridge(name)?;
        match bridge.created_identity(name).await {
            Ok(Some(spec)) => {
                let current = self
                    .entries
                    .read()
                    .await
                    .get(name)
                    .map(|entry| (entry.created, entry.spec == spec));
                // Registered from this very row: nothing to change.
                if matches!(current, Some((true, true))) {
                    return Ok(true);
                }
                // The row is the identity's one owner: its spec replaces
                // what was registered, a roster's registration included.
                let lifecycle_lock = self.lifecycle_lock_for(name).await;
                let _lifecycle_guard = lifecycle_lock.lock().await;
                self.register_created_locked(spec).await;
                Ok(true)
            }
            Ok(None) => {
                self.forget_created_registration(name).await;
                if self.contains(name).await {
                    return Ok(true);
                }
                let Some(entry) = self.core_entry_of_name(name).await? else {
                    return Ok(false);
                };
                if entry.is_created_entry() {
                    // An entry whose row carries no spec this build reads is
                    // no identity this runtime serves.
                    return Err(IdentityRuntimeError::UnknownIdentity(name.clone()));
                }
                match self.unregistered_entry_refusal(name, &entry).await {
                    Some(refusal) => Err(refusal),
                    None => Ok(false),
                }
            }
            Err(BridgeError::Unsupported { .. }) => Ok(true),
            Err(error) => Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: name.clone(),
                detail: format!("reading the identity's row in the mob's identity store: {error}"),
            }),
        }
    }

    /// Register `name`, whose record is its row, from that row; a
    /// registration a roster pass or another door made meanwhile stands. A
    /// name whose row Core no longer holds (removed meanwhile) or whose row
    /// carries no spec, and a name over a bridge that cannot read rows, is
    /// unknown to this runtime; a read that failed refuses, retryable. It
    /// takes no lifecycle lock: the registration is one step under the
    /// registration table's write lock.
    async fn register_created_entry(
        &self,
        name: &AgentIdentity,
    ) -> Result<bool, IdentityRuntimeError> {
        let bridge = self.core_bridge(name)?;
        let spec = match bridge.created_identity(name).await {
            Ok(Some(spec)) => spec,
            Ok(None) | Err(BridgeError::Unsupported { .. }) => {
                return Err(IdentityRuntimeError::UnknownIdentity(name.clone()));
            }
            Err(error) => {
                return Err(IdentityRuntimeError::IdentityHistoryUnavailable {
                    identity: name.clone(),
                    detail: format!(
                        "reading the identity's row in the mob's identity store: {error}"
                    ),
                });
            }
        };
        self.register_created_if_absent(spec).await;
        Ok(true)
    }

    /// Register the member Core is about to build, `identity`'s, when its
    /// record is its row: from that row, as a door would
    /// ([`Self::admit_unregistered_name`]), so Meta's build preparer
    /// prepares it as a registered identity's (the host's customizer runs,
    /// its tools are published into the identity's stable dispatcher, which
    /// Meta's spawn customizer attached to the build, and the build is
    /// recorded as the identity's). `Ok(false)` when Core holds no such
    /// entry of it, its row carries no spec, or the bridge cannot read rows.
    /// It runs inside Core's build of the member, so it never waits on the
    /// identity's lifecycle lock (a lifecycle operation holding it may be
    /// the one Core builds for): the registration is one step under the
    /// registration table's write lock, and one already made stands.
    pub(crate) async fn register_created_member_for_build(
        &self,
        identity: &AgentIdentity,
    ) -> Result<bool, String> {
        self.created_member_row_for_build(identity)
            .await
            .map(|row| row.is_some())
    }

    /// [`Self::register_created_member_for_build`], answering the spec the
    /// identity's row holds now: what the seat of its member is composed
    /// from, so the composition follows a row Core changed since the
    /// identity was registered (one store read, no lifecycle lock; the
    /// registration itself is left to the doors). `Ok(None)` when Core holds
    /// no such entry of it, its row carries no spec, or the bridge cannot
    /// read rows.
    pub(crate) async fn created_member_row_for_build(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<DurableAgentSpec>, String> {
        let Some(bridge) = self.bridge.as_ref() else {
            return Ok(None);
        };
        match bridge.created_identity(identity).await {
            Ok(Some(spec)) => {
                self.register_created_if_absent(spec.clone()).await;
                Ok(Some(spec))
            }
            Ok(None) | Err(BridgeError::Unsupported { .. }) => Ok(None),
            Err(error) => Err(format!(
                "the identity's row in the mob's identity store could not be read: {error}"
            )),
        }
    }

    /// Record `spec`, a row's spec, as its identity's registration, while
    /// the caller holds its lifecycle lock. A wake refusal recorded for it
    /// survives, as for any re-registration, and so does what the roster
    /// said of its name: a registration the roster made lists the name, so
    /// the row's registration that replaces it supersedes that listing from
    /// now (an adoption between two roster passes), and a row's own
    /// registration keeps the mark the last roster read gave it.
    pub(super) async fn register_created_locked(&self, spec: DurableAgentSpec) {
        self.append_changed_instructions_on_registration(&spec)
            .await;
        let identity = spec.identity.clone();
        let bootstrap_generation = self.current_bootstrap_generation();
        {
            let mut entries = self.entries.write().await;
            let existing = entries.get(&identity);
            let wake_refusal = existing.and_then(|existing| existing.wake_refusal.clone());
            let roster_listing_superseded = existing
                .is_some_and(|existing| !existing.created || existing.roster_listing_superseded);
            entries.insert(
                identity.clone(),
                Self::created_entry(
                    spec,
                    bootstrap_generation,
                    wake_refusal,
                    roster_listing_superseded,
                ),
            );
            entries.note_registration(&identity);
        }
        self.ensure_registration_channels(identity).await;
    }

    /// Record `spec`, a row's spec, as its identity's registration, unless
    /// the identity is registered already: the check and the record are one
    /// step under the registration table's write lock, so a registration
    /// made meanwhile (a roster pass's, a door's) stands. No lifecycle lock
    /// is taken or needed: nothing is replaced.
    async fn register_created_if_absent(&self, spec: DurableAgentSpec) {
        let identity = spec.identity.clone();
        let bootstrap_generation = self.current_bootstrap_generation();
        {
            let mut entries = self.entries.write().await;
            entries
                .entry(identity.clone())
                .or_insert_with(|| Self::created_entry(spec, bootstrap_generation, None, false));
            entries.note_registration(&identity);
        }
        self.ensure_registration_channels(identity).await;
    }

    /// The registration of `spec`, read from its identity's row.
    fn created_entry(
        spec: DurableAgentSpec,
        bootstrap_generation: u64,
        wake_refusal: Option<super::super::types::WakeRefusal>,
        roster_listing_superseded: bool,
    ) -> IdentityEntry {
        IdentityEntry {
            spec,
            bootstrap_generation,
            wake_refusal,
            last_delivery_error: None,
            last_reload: None,
            declaration_refused: false,
            created: true,
            roster_listing_superseded,
        }
    }

    /// What a registration of `identity` keeps beside its spec: its event
    /// channel, kept across re-registrations (its subscribers belong to the
    /// identity's life, not to its record), and, when the host composes an
    /// agent customizer, its stable customizer tool dispatcher. Meta's spawn
    /// customizer attaches that dispatcher to every build of the identity's
    /// member, and the build preparer publishes the host customizer's tools
    /// into it.
    async fn ensure_registration_channels(&self, identity: AgentIdentity) {
        if let Some(registry) = self.customizer_tools.read().await.clone() {
            registry.ensure(&identity);
        }
        self.event_channels
            .write()
            .await
            .entry(identity)
            .or_default();
    }

    /// Forget the registration of `identity`, read from a row Core no
    /// longer held when the roster pass or a delivery door read it, under
    /// its lifecycle lock: only while its registration is still the row's
    /// and Core's entry of its name, read again under the lock, is no such
    /// entry (one a door registered after the pass's read stays). A read
    /// that fails keeps the registration for a later pass.
    async fn forget_created_registration(&self, identity: &AgentIdentity) {
        let lifecycle_lock = self.lifecycle_lock_for(identity).await;
        let _lifecycle_guard = lifecycle_lock.lock().await;
        let created = self
            .entries
            .read()
            .await
            .get(identity)
            .is_some_and(|entry| entry.created);
        if !created {
            return;
        }
        match self.core_entry_of_name(identity).await {
            Ok(Some(entry)) if entry.is_created_entry() => return,
            Ok(_) => {}
            Err(error) => {
                tracing::debug!(
                    %identity,
                    %error,
                    "Core's entry of the identity's name did not read; its registration stays \
                     until a later roster pass"
                );
                return;
            }
        }
        self.event_channels.write().await.remove(identity);
        let mut entries = self.entries.write().await;
        entries.remove(identity);
        entries.note_registration(identity);
    }

    /// The refusal of a new or changed schedule for `identity` while Core
    /// holds it archived ([`IdentityRuntimeError::IdentityArchived`], the
    /// refusal of a delivery to it), read from Core's entry of its name.
    /// `Ok(None)` for an identity of any other standing, and for a name Core
    /// holds no entry of; `Err` when Core could not serve the read, never
    /// read as "not archived".
    pub(crate) async fn archived_refusal(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<IdentityRuntimeError>, IdentityRuntimeError> {
        let archived = matches!(
            self.core_entry_of_name(identity).await?,
            Some(entry)
                if entry.member.is_none()
                    && entry.unseated == Some(meerkat_mob::UnseatedEntryCause::Archived)
        );
        Ok(archived.then(|| IdentityRuntimeError::IdentityArchived {
            identity: identity.clone(),
        }))
    }

    /// The refusal of a delivery, a wake or a grant to `identity` when Core
    /// holds no member of it, answered from Core's entry of its name:
    /// archived, a final refusal naming the archive
    /// ([`IdentityRuntimeError::IdentityArchived`]: its unarchive seats it
    /// again); awaiting its host's preparation, its held creation or its
    /// seat, retryable ([`IdentityRuntimeError::IdentityWakeRetryable`]).
    /// `None` for any other entry (an identity its host creates on its first
    /// use included), and for one Core holds a member of, which the caller
    /// answers with its view state; a read Core could not serve refuses,
    /// retryable.
    pub(super) async fn unseated_refusal(
        &self,
        identity: &AgentIdentity,
    ) -> Option<IdentityRuntimeError> {
        let entry = match self.core_entry_of_name(identity).await {
            Ok(Some(entry)) => entry,
            Ok(None) => return None,
            Err(error) => return Some(error),
        };
        if entry.member.is_some() {
            return None;
        }
        let detail = match entry.unseated? {
            meerkat_mob::UnseatedEntryCause::Archived => {
                return Some(IdentityRuntimeError::IdentityArchived {
                    identity: identity.clone(),
                });
            }
            meerkat_mob::UnseatedEntryCause::PreparationPending => {
                "the identity awaits its host's preparation: Core seats its member once the \
                 host settles it. Nothing was delivered; deliver again then"
            }
            meerkat_mob::UnseatedEntryCause::HeldCreation => {
                "the identity awaits its held creation by its host. Nothing was delivered; \
                 deliver again once its host created it"
            }
            meerkat_mob::UnseatedEntryCause::SeatOwed => {
                "Core owes the identity its seat. Nothing was delivered; deliver again once \
                 Core seated it"
            }
            _ => return None,
        };
        Some(IdentityRuntimeError::IdentityWakeRetryable {
            identity: identity.clone(),
            session_id: None,
            detail: detail.to_string(),
        })
    }

    /// Whether Core holds `identity` with no member because it awaits its
    /// host's preparation: Core's entry of the name says so. `false` for
    /// any other entry, and for a read Core could not serve.
    pub(super) async fn awaits_host_preparation(&self, identity: &AgentIdentity) -> bool {
        matches!(
            self.core_entry_of_name(identity).await,
            Ok(Some(entry)) if entry.awaits_host_preparation()
        )
    }
}
