//! Declaring roster identities in Core's mob.
//!
//! A registration declares its identity in Core's mob through Core's
//! declared apply ([`SessionBridge::apply_declared_roster`]): Core's
//! MobMachine decides the identity's verdict from the declaration and Core's
//! member facts (a Dormant seat, a kept member, a restamp, a held role move,
//! a refusal), and Core realizes it. Meta decides nothing about the member:
//! Core's answer is the identity's answer, typed.
//!
//! A declaration carries, from the sources Meta already keeps:
//! - the identity's roster spec. The first round declares its lifecycle
//!   facts only, and Core answers `BuildRequired` for an identity whose
//!   verdict builds a member (an owed seat, a fresh life, a rotation onto a
//!   fresh session); only such an identity is declared again, with the build
//!   the host's customizer composes. An identity Core keeps calls no
//!   customizer;
//! - whether the host holds the identity's creation for its held protocol: a
//!   running held pass covers it, or it owes its host a held completion. When
//!   the record of owed completions cannot be read, the identity is declared
//!   held, so nothing is created outside its held protocol;
//! - its pending first-boot row, as a first-boot request. A row Core's
//!   history shows carried out already is declared as a resume of the
//!   session Core holds the identity on, which ends Core's first-boot
//!   preparation of it and starts nothing; a row Core's history contradicts
//!   refuses the identity before Core is asked. The manifest drops exactly
//!   the rows Core names carried out;
//! - this activation's declared role migrations, which the session bridge
//!   adds.
//!
//! The lifecycle projection's cursor is prepared before Core is asked, as
//! for every seat-like step, so a seat the declaration makes tells its
//! customizer `after_create`.
//!
//! The declaration runs under the identity's lifecycle lock, and the host's
//! customizer runs with no lifecycle lock held: it may call into other
//! identities. Core serializes its declared applies: an apply that meets
//! another one in progress is declared again after a short wait, within
//! [`DECLARED_APPLY_PENDING_WAIT`]. A door's declaration of the one identity
//! it acts on (a send, a dispatch, a materialization) that Core leaves to its
//! next apply, because a lifecycle operation of the identity's member is in
//! flight (a wake, as the kickoff of the fresh life a reset seated; its spawn;
//! its retirement), waits for that operation to end, on Core's machine state,
//! and is declared again within the same bound: the door then acts on what
//! Core decides once the member settled. A roster pass leaves such an
//! identity to its next apply.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use meerkat_core::types::SessionId;

use super::super::bridge::{
    BridgeError, DeclaredIdentity, DeclaredIdentityAnswer, DeclaredRosterRequest,
    MemberRuntimeBinding, ResumeSessionOutcome, UnlistedIdentityAnswer,
};
use super::super::contracts::AgentCustomizer;
use super::super::first_boot_manifest::FirstBootRowKind;
use super::super::first_boot_manifest::{FirstBootRow, FirstBootRowState};
use super::super::orchestrator::RestoreOutcome;
use super::super::types::{
    AgentBuildContext, AgentBuildDraft, AgentIdentity, DurableAgentSpec, ManagedPeerEdge,
};
use super::super::types::{FirstBootWait, IdentityLifecycleState};
use super::{
    CANDIDATE_CREATE_MEMBER, CANDIDATE_FIRST_BOOT_FRESH, CANDIDATE_FRESH_SESSION,
    CANDIDATE_MOVE_ROLE, CANDIDATE_RESUME_MEMBER, FirstBootRows, IdentityRuntime,
    IdentityRuntimeError, SessionBridge, WakeHold, binding_spawned_for_identity,
    classify_wake_failure, deterministic_build_rejection_reason, live_binding_runtime_id,
    refuse_runtime_plane_creation,
};

/// How long a registration keeps declaring its identity again while another
/// declared apply of the mob is in progress, before it answers
/// [`IdentityRuntimeError::DeclarationNotApplied`], retryable; and how long a
/// door waits for a lifecycle operation of its identity's member in flight,
/// before it answers Core's deferral of its declaration.
pub(super) const DECLARED_APPLY_PENDING_WAIT: Duration = Duration::from_secs(15);

/// The first wait before a registration declares its identity again after
/// meeting another apply in progress; each wait doubles, up to
/// [`DECLARED_APPLY_PENDING_MAX_BACKOFF`].
const DECLARED_APPLY_PENDING_FIRST_BACKOFF: Duration = Duration::from_millis(20);

/// The longest single wait between two declarations of one registration.
const DECLARED_APPLY_PENDING_MAX_BACKOFF: Duration = Duration::from_secs(1);

/// Which registration a declaration of one identity records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Registration {
    /// A registration, new or again ([`IdentityRuntime::register`]).
    Register,
    /// An update of a registered identity's row
    /// ([`IdentityRuntime::update_spec`]).
    Update,
}

/// What a declaration of some identities carries besides their specs, read
/// before Core is asked, with no lifecycle lock held.
pub(super) struct DeclarationInputs {
    /// The first-boot request each identity's pending row carries.
    first_boot: BTreeMap<AgentIdentity, meerkat_mob::FirstBootRequest>,
    /// The identities whose creation the host holds for its held protocol.
    held: BTreeSet<AgentIdentity>,
    /// The identities refused before Core is asked: a first-boot row Core's
    /// history contradicts.
    refused: BTreeMap<AgentIdentity, IdentityRuntimeError>,
    /// Whether a first-boot row was settled in memory while reading: a row
    /// Core's history shows carried out, whose identity Core no longer holds
    /// seated.
    rows_settled: bool,
}

/// What a declaration of an identity does with its pending first-boot row
/// ([`first_boot_row_carry`]).
pub(super) enum FirstBootRowCarry {
    /// The declaration carries this request to Core.
    Request(meerkat_mob::FirstBootRequest),
    /// The row is carried out and Core holds the identity seated on no
    /// session: nothing is carried, and a declaration settles the row.
    Settled,
    /// Core's history contradicts the row: the identity is refused before
    /// Core is asked.
    Refused(IdentityRuntimeError),
}

/// What a declaration of `identity` does with its pending first-boot `row`,
/// by the row's state in Core's member `history`. A read: nothing is settled
/// here.
///
/// A row still to do carries its own request. A row carried out already
/// carries a resume of the session Core holds the identity on, which ends
/// Core's first-boot preparation of it and starts nothing; an identity Core
/// holds seated on no session has its preparation ended by the seat its
/// declaration owes, and carries nothing.
pub(super) fn first_boot_row_carry(
    identity: &AgentIdentity,
    row: &FirstBootRow,
    history: &meerkat_mob::MemberBindingHistory,
) -> FirstBootRowCarry {
    match row.state_in(history) {
        FirstBootRowState::ToDo => FirstBootRowCarry::Request(match row {
            FirstBootRow::Resume { session, .. } => meerkat_mob::FirstBootRequest::Resume {
                session_id: session.clone(),
            },
            FirstBootRow::Fresh { .. } => meerkat_mob::FirstBootRequest::Fresh,
        }),
        FirstBootRowState::Done => {
            let member = crate::member_comms_id::roster_member_id_for_identity(identity.as_str());
            match history
                .last_binding(&member)
                .filter(|binding| binding.is_live())
                .and_then(|binding| binding.session_id().cloned())
            {
                Some(session_id) => {
                    FirstBootRowCarry::Request(meerkat_mob::FirstBootRequest::Resume { session_id })
                }
                None => FirstBootRowCarry::Settled,
            }
        }
        FirstBootRowState::Contradicted {
            core_session,
            detail,
        } => FirstBootRowCarry::Refused(IdentityRuntimeError::FirstBootRowRefused {
            identity: identity.clone(),
            kind: row.kind(),
            manifest_session: row.session().clone(),
            core_session,
            detail,
        }),
    }
}

/// How a roster's declaration holds the declared identities' lifecycle locks
/// ([`IdentityRuntime::declare_roster`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclarationLocks {
    /// The declaration takes the lifecycle lock of each identity it declares,
    /// in one stable order, for each of its apply steps, and holds none while
    /// the identities' builds are composed: the roster pass, a fleet's
    /// membership.
    Take,
    /// The caller holds the lifecycle lock of the declaration's one identity
    /// for the whole declaration: a door that seats its identity before it
    /// acts on it.
    Held,
}

/// What a roster's declaration in Core's mob answered
/// ([`IdentityRuntime::declare_roster`]).
pub(crate) struct RosterDeclaration {
    /// Each declared identity's outcome: Core's answer, or a refusal made
    /// before Core was asked (the first-boot manifest, Core's member history
    /// or the lifecycle projection's cursor could not be read, the
    /// identity's first-boot row contradicts Core's history, its build
    /// could not be composed) or when Core answered nothing for it.
    pub(crate) outcomes:
        BTreeMap<AgentIdentity, Result<DeclaredIdentityAnswer, IdentityRuntimeError>>,
    /// What a complete roster's apply did with each identity Core held
    /// declared that the roster does not list.
    pub(crate) unlisted: BTreeMap<AgentIdentity, UnlistedIdentityAnswer>,
    /// The build each identity was declared with when its verdict built a
    /// member: the host's composed build.
    pub(crate) composed: BTreeMap<AgentIdentity, AgentBuildDraft>,
}

/// What a roster pass does with an identity Core answers hosted on its first
/// use ([`DeclaredIdentityAnswer::HostedOnFirstUse`]: placed on a member
/// host, or bound to an external runtime, and held by no member).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostedIdentities {
    /// Its host creates its member now, through Core's ordinary create (the
    /// default pass).
    CreateNow,
    /// It is left for its first use: its first delivery, or the background
    /// warm, creates it (the lazy passes).
    LeaveForFirstUse,
}

/// What a roster pass made of its identities
/// ([`IdentityRuntime::declare_roster_pass`]).
pub(crate) struct RosterPassOutcomes {
    /// Each listed identity's restore outcome.
    pub(crate) outcomes: BTreeMap<AgentIdentity, RestoreOutcome>,
    /// What a complete roster did with each identity Core held declared
    /// that it does not list.
    pub(crate) unlisted: BTreeMap<AgentIdentity, UnlistedIdentityAnswer>,
}

/// What a door's declaration of its one identity left
/// ([`IdentityRuntime::declare_identity_locked`]).
pub(crate) struct SeatOutcome {
    /// Core held the identity's member before the declaration and kept it:
    /// nothing was seated, moved or created for it.
    pub(crate) already_seated: bool,
    /// The session the declaration bound the identity's member to, when it
    /// bound one.
    pub(crate) session_id: Option<SessionId>,
    /// The declaration bound the member to a session it started: a fresh
    /// seat, a fresh life, a move to a fresh session, or a hosted create.
    pub(crate) minted: bool,
    /// The build the declaration carried: the host's composed build, or the
    /// spec's base draft when nothing was built.
    pub(crate) draft: AgentBuildDraft,
}

/// The reset a declaration recorded for a first-boot `Fresh` row before it
/// asked Core ([`IdentityRuntime::apply_declaration`]): what settles or takes
/// back the record once Core answered.
struct FreshReset {
    identity: AgentIdentity,
    /// The retirement record the reset owes (`None` when Core held no
    /// incarnation of the identity's that the rotation ends or follows).
    retiring: Option<super::lifecycle_projection::PreparedRetirement>,
    /// The head of Core's journal before Core was asked.
    asked_after: Option<u64>,
    /// The fact the rotation journals first.
    first: super::lifecycle_projection::StepFirstFact,
}

/// One declaration's answers, and what settles once the declared
/// identities' lifecycle locks are released
/// ([`IdentityRuntime::finish_declaration`]).
pub(super) struct AppliedDeclaration {
    /// Each declared identity's outcome: Core's answer, or a refusal before
    /// Core was asked.
    pub(super) outcomes:
        BTreeMap<AgentIdentity, Result<DeclaredIdentityAnswer, IdentityRuntimeError>>,
    /// What a complete roster's apply did with each identity Core held
    /// declared that the roster does not list.
    pub(super) unlisted: BTreeMap<AgentIdentity, UnlistedIdentityAnswer>,
    /// The identities Core bound to a session: their views settle as a
    /// wake's do.
    pub(super) bound: Vec<AgentIdentity>,
    /// Whether a first-boot row was settled: the manifest is rewritten.
    pub(super) rows_settled: bool,
}

impl IdentityRuntime {
    /// Declare `spec`'s identity in Core's mob ([`Self::register`],
    /// [`Self::update_spec`]) and record the spec as the identity's
    /// registration, whatever Core answers (a refusal before Core is asked
    /// included), under the identity's lifecycle lock: the registration is
    /// the host's declaration, and the identity's doors answer Core's
    /// refusal typed, declaring it again. With no session bridge there is no
    /// Core mob: the spec is recorded and the answer is
    /// [`DeclaredIdentityAnswer::RecordedOnly`].
    pub(super) async fn declare_registration(
        &self,
        spec: DurableAgentSpec,
        registration: Registration,
    ) -> Result<DeclaredIdentityAnswer, IdentityRuntimeError> {
        let identity = spec.identity.clone();
        let lifecycle_lock = self.lifecycle_lock_for(&identity).await;
        let Some(bridge) = self.bridge.clone() else {
            let _lifecycle_guard = lifecycle_lock.lock().await;
            self.record_registration(spec, registration, None).await?;
            return Ok(DeclaredIdentityAnswer::RecordedOnly);
        };
        let specs = std::slice::from_ref(&spec);
        let mut composed = BTreeMap::new();
        let pending_deadline = Instant::now() + DECLARED_APPLY_PENDING_WAIT;
        let mut pending_backoff = DECLARED_APPLY_PENDING_FIRST_BACKOFF;
        loop {
            let inputs = match self.declaration_inputs(&bridge, specs).await {
                Ok(inputs) => inputs,
                Err(error) => {
                    let _lifecycle_guard = lifecycle_lock.lock().await;
                    self.record_registration(spec.clone(), registration, None)
                        .await?;
                    return Err(error);
                }
            };
            let (outcome, bound, rows_settled) = {
                let _lifecycle_guard = lifecycle_lock.lock().await;
                if registration == Registration::Update
                    && !self.entries.read().await.contains_key(&identity)
                {
                    return Err(IdentityRuntimeError::UnknownIdentity(identity));
                }
                match self
                    .apply_declaration(&bridge, specs, inputs, &composed, false)
                    .await
                {
                    Ok(mut applied) => {
                        let outcome = applied.outcomes.remove(&identity).unwrap_or_else(|| {
                            Err(IdentityRuntimeError::DeclarationNotApplied {
                                retryable: false,
                                detail: format!("Core answered no declaration of {identity}"),
                            })
                        });
                        // The first round of a verdict that builds a member
                        // asks for its build: the round that declares it with
                        // the build answers.
                        let build_owed = composed.is_empty()
                            && matches!(&outcome, Ok(DeclaredIdentityAnswer::BuildRequired));
                        if !build_owed {
                            // The registration and Core's answer for the
                            // views land in one write: no view reads the
                            // registration without its note.
                            let refused = self.refusal_note(&identity, &outcome);
                            self.record_registration(spec.clone(), registration, refused)
                                .await?;
                        }
                        (outcome, applied.bound, applied.rows_settled)
                    }
                    // Nothing was declared, retryably: decided below, once
                    // the lifecycle lock is released.
                    Err(
                        error @ IdentityRuntimeError::DeclarationNotApplied {
                            retryable: true, ..
                        },
                    ) => (Err(error), Vec::new(), false),
                    Err(error) => return Err(error),
                }
            };
            self.finish_declaration(&bound, rows_settled).await;
            match outcome {
                // Another apply of the mob held Core's apply: nothing was
                // declared, and the identity is declared again once that
                // apply has had time to end.
                Err(IdentityRuntimeError::DeclarationNotApplied {
                    retryable: true,
                    detail,
                }) if Instant::now() + pending_backoff < pending_deadline => {
                    tracing::debug!(
                        %identity,
                        %detail,
                        "nothing was declared, retryably; the identity is declared again"
                    );
                    tokio::time::sleep(pending_backoff).await;
                    pending_backoff = (pending_backoff * 2).min(DECLARED_APPLY_PENDING_MAX_BACKOFF);
                    continue;
                }
                // The verdict builds a member and the first round declared
                // the identity's lifecycle facts only: the host's customizer
                // composes the build, with no lifecycle lock held, and the
                // identity is declared again with it, once.
                Ok(DeclaredIdentityAnswer::BuildRequired) if composed.is_empty() => {}
                outcome => return outcome,
            }
            let customizer = self.installed_agent_customizer().await;
            let active_peers: Vec<AgentIdentity> =
                self.entries.read().await.keys().cloned().collect();
            let managed_edges = self.desired_peer_edges.read().await.clone();
            let draft = self
                .compose_declared_build(&spec, customizer.as_deref(), active_peers, managed_edges)
                .await?;
            composed.insert(identity.clone(), draft);
        }
    }

    /// Declare `specs` in Core's mob as one roster, the host's whole roster
    /// when `complete` (Core then unlists each identity it holds declared
    /// that the roster does not list, and retires its member), and answer
    /// each identity ([`RosterDeclaration`]). Core's MobMachine decides each
    /// identity's verdict, and Core realizes it.
    ///
    /// The first round declares each identity's lifecycle facts only. Each
    /// identity whose verdict builds a member (Core answers
    /// [`DeclaredIdentityAnswer::BuildRequired`]) is declared again, once,
    /// in a partial roster, with the build the host's customizer composes
    /// (`customizer`, or the installed one), at most
    /// [`super::super::orchestrator::identity_restore_concurrency`] at once;
    /// a roster Core keeps calls no customizer. The builds name the roster's
    /// identities and the registered ones as their active peers.
    ///
    /// With `register`, each identity Core answered is registered with its
    /// spec, under its lifecycle lock, in its apply's step, whatever the
    /// answer: the registration is the host's declaration. Each answer is
    /// noted for the views then ([`Self::note_declaration_answer`]): an
    /// identity Core refuses for good reads Broken with no member.
    ///
    /// An apply that meets another apply of the mob in progress is applied
    /// again after a short wait, within [`DECLARED_APPLY_PENDING_WAIT`]. A
    /// refusal or failure of the whole apply (no answer from Core, an
    /// unreadable first-boot manifest) is each identity's outcome: it never
    /// fails the others' answers, and a complete roster whose apply did not
    /// run unlists nothing.
    pub(crate) async fn declare_roster(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
        complete: bool,
        locks: DeclarationLocks,
        register: bool,
        customizer: Option<&dyn AgentCustomizer>,
    ) -> RosterDeclaration {
        self.declare_roster_with(
            bridge,
            specs,
            complete,
            locks,
            register,
            customizer,
            BTreeMap::new(),
        )
        .await
    }

    /// [`Self::declare_roster`] with the builds in `composed` carried from
    /// the first round: an identity whose build a caller composed already is
    /// declared with it, and no customizer is asked for it again.
    #[allow(clippy::too_many_arguments)]
    async fn declare_roster_with(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
        complete: bool,
        locks: DeclarationLocks,
        register: bool,
        customizer: Option<&dyn AgentCustomizer>,
        composed: BTreeMap<AgentIdentity, AgentBuildDraft>,
    ) -> RosterDeclaration {
        let mut declaration = RosterDeclaration {
            outcomes: BTreeMap::new(),
            unlisted: BTreeMap::new(),
            composed,
        };
        let mut peers = self
            .entries
            .read()
            .await
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        peers.extend(specs.iter().map(|spec| spec.identity.clone()));
        let peers = peers.into_iter().collect::<Vec<_>>();
        // The first apply can borrow the caller's entire roster. Copy only
        // the specs Core asks us to build for the partial apply.
        let mut round = specs;
        let mut next_round;
        let mut round_complete = complete;
        loop {
            let (mut outcomes, unlisted) = self
                .apply_roster_round(
                    bridge,
                    round,
                    round_complete,
                    locks,
                    register,
                    &declaration.composed,
                )
                .await;
            declaration.unlisted.extend(unlisted);
            let mut build_required = Vec::new();
            for spec in round {
                match outcomes.get(&spec.identity) {
                    // The verdict builds a member and this round declared the
                    // identity's lifecycle facts only: it is declared again
                    // with its composed build.
                    Some(Ok(DeclaredIdentityAnswer::BuildRequired))
                        if !declaration.composed.contains_key(&spec.identity) =>
                    {
                        build_required.push(spec.clone());
                    }
                    _ => {}
                }
            }
            // Keep the second round in roster order. Remove just its pending
            // answers by key instead of searching its specs for every answer.
            for spec in &build_required {
                outcomes.remove(&spec.identity);
            }
            declaration.outcomes.append(&mut outcomes);
            if build_required.is_empty() {
                break;
            }
            let drafts = self
                .compose_declared_builds(&build_required, customizer, &peers)
                .await;
            next_round = Vec::with_capacity(build_required.len());
            for (spec, draft) in build_required.into_iter().zip(drafts) {
                match draft {
                    Ok(draft) => {
                        declaration.composed.insert(spec.identity.clone(), draft);
                        next_round.push(spec);
                    }
                    Err(error) => {
                        declaration
                            .outcomes
                            .insert(spec.identity.clone(), Err(error));
                    }
                }
            }
            // The roster's unlisting was the first round's: the identities
            // declared again are part of it.
            round = &next_round;
            round_complete = false;
            if round.is_empty() {
                break;
            }
        }
        declaration
    }

    /// One apply of [`Self::declare_roster`]: `specs` declared as one roster
    /// (`complete` or partial) with their builds in `composed`, under their
    /// lifecycle locks when `locks` says so, applied again while another
    /// apply of the mob is in progress (within
    /// [`DECLARED_APPLY_PENDING_WAIT`]). A door's declaration of its one
    /// identity (`locks` [`DeclarationLocks::Held`]) that Core leaves to its
    /// next apply is applied again once the lifecycle operation of the
    /// identity's member in flight ended, within the same bound
    /// ([`Self::door_waits_out_member_lifecycle`]). Answers each identity,
    /// and what a complete roster unlisted.
    async fn apply_roster_round(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
        complete: bool,
        locks: DeclarationLocks,
        register: bool,
        composed: &BTreeMap<AgentIdentity, AgentBuildDraft>,
    ) -> (
        BTreeMap<AgentIdentity, Result<DeclaredIdentityAnswer, IdentityRuntimeError>>,
        BTreeMap<AgentIdentity, UnlistedIdentityAnswer>,
    ) {
        let pending_deadline = Instant::now() + DECLARED_APPLY_PENDING_WAIT;
        let mut pending_backoff = DECLARED_APPLY_PENDING_FIRST_BACKOFF;
        let mut declared_again_unwaited = false;
        loop {
            let inputs = match self.declaration_inputs(bridge, specs).await {
                Ok(inputs) => inputs,
                Err(error) => return (refused_alike(specs, &error), BTreeMap::new()),
            };
            let mut guards = Vec::new();
            if locks == DeclarationLocks::Take {
                let mut ordered = specs
                    .iter()
                    .map(|spec| spec.identity.clone())
                    .collect::<BTreeSet<_>>();
                // A complete roster's apply unlists each identity Core holds
                // declared that it does not list, and retires its member:
                // each registered identity it does not list is this step's
                // too, so the side effects of that retirement wait for the
                // step's answer, as a listed identity's do.
                if complete {
                    ordered.extend(self.entries.read().await.keys().cloned());
                }
                for identity in &ordered {
                    guards.push(self.lifecycle_lock_for(identity).await.lock_owned().await);
                }
            }
            // The incarnations the complete roster's seal may retire, kept
            // for their retirement hook under their lifecycle locks before
            // Core is asked, with the registrations their sessions hold.
            let unlisting = if complete && locks == DeclarationLocks::Take {
                self.keep_unlisting_incarnations(specs).await
            } else {
                Vec::new()
            };
            let applied = match self
                .apply_declaration(bridge, specs, inputs, composed, complete)
                .await
            {
                Ok(applied) => applied,
                // Another apply of the mob held Core's apply: nothing was
                // declared, and the roster is declared again once that apply
                // has had time to end.
                Err(IdentityRuntimeError::DeclarationNotApplied {
                    retryable: true,
                    detail,
                }) if Instant::now() + pending_backoff < pending_deadline => {
                    self.settle_unlisting_incarnations(unlisting, &BTreeMap::new())
                        .await;
                    drop(guards);
                    tracing::debug!(
                        identities = specs.len(),
                        %detail,
                        "nothing was declared, retryably; the roster is declared again"
                    );
                    tokio::time::sleep(pending_backoff).await;
                    pending_backoff = (pending_backoff * 2).min(DECLARED_APPLY_PENDING_MAX_BACKOFF);
                    continue;
                }
                Err(error) => {
                    self.settle_unlisting_incarnations(unlisting, &BTreeMap::new())
                        .await;
                    drop(guards);
                    return (refused_alike(specs, &error), BTreeMap::new());
                }
            };
            self.settle_unlisting_incarnations(unlisting, &applied.unlisted)
                .await;
            for spec in specs {
                // The first round of a verdict that builds a member asks
                // for its build: the round that declares it with the build
                // registers it, and answers it for the views. An identity
                // not registered yet is registered now, so the builds the
                // round composes, which name the roster's identities as
                // their peers, reach it.
                let outcome = applied.outcomes.get(&spec.identity);
                let build_owed = !composed.contains_key(&spec.identity)
                    && matches!(outcome, Some(Ok(DeclaredIdentityAnswer::BuildRequired)));
                if build_owed {
                    if register && !self.entries.read().await.contains_key(&spec.identity) {
                        self.register_locked(spec.clone()).await;
                    }
                    continue;
                }
                if register {
                    // The registration and Core's answer for the views land
                    // in one write: no view reads the registration without
                    // its note.
                    let refused =
                        outcome.and_then(|outcome| self.refusal_note(&spec.identity, outcome));
                    self.register_locked_noting(spec.clone(), refused).await;
                } else if let Some(outcome) = outcome {
                    self.note_declaration_answer(&spec.identity, outcome).await;
                }
            }
            drop(guards);
            // A door settles its identity's views itself, once, with its own
            // step.
            let bound: &[AgentIdentity] = match locks {
                DeclarationLocks::Take => &applied.bound,
                DeclarationLocks::Held => &[],
            };
            self.finish_declaration(bound, applied.rows_settled).await;
            // A door acts on its identity now: a declaration Core left to its
            // next apply waits for the lifecycle operation of the member in
            // flight and is applied again. A roster pass leaves it to its
            // next apply.
            if locks == DeclarationLocks::Held
                && self
                    .door_waits_out_member_lifecycle(
                        bridge,
                        specs,
                        &applied.outcomes,
                        pending_deadline,
                        &mut declared_again_unwaited,
                    )
                    .await
            {
                continue;
            }
            return (applied.outcomes, applied.unlisted);
        }
    }

    /// Whether a door declares its one identity again after Core's answer
    /// `outcomes`: Core left the declaration to its next apply
    /// ([`DeclaredIdentityAnswer::Deferred`]), and the lifecycle operation of
    /// the identity's member in flight (a wake, as the kickoff of a fresh life
    /// a reset seated, or a delivery's; its spawn; its retirement) ended
    /// before `deadline`, read on Core's machine state
    /// ([`SessionBridge::wait_member_lifecycle_settled`]), so Core decides the
    /// declaration again on settled facts. When nothing was in flight as the
    /// wait began (the operation ended before it, or Core left the declaration
    /// for another cause), the identity is declared again once
    /// (`declared_again_unwaited`), never more, so a deferral no operation's
    /// end clears is answered at once. An operation still in flight at
    /// `deadline`, and a wait the bridge cannot make, leave Core's answer as
    /// it is: the door's typed retryable refusal.
    async fn door_waits_out_member_lifecycle(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
        outcomes: &BTreeMap<AgentIdentity, Result<DeclaredIdentityAnswer, IdentityRuntimeError>>,
        deadline: Instant,
        declared_again_unwaited: &mut bool,
    ) -> bool {
        let [spec] = specs else {
            return false;
        };
        let identity = &spec.identity;
        let Some(Ok(DeclaredIdentityAnswer::Deferred { reason })) = outcomes.get(identity) else {
            return false;
        };
        tracing::debug!(
            %identity,
            %reason,
            "Core left the declaration to its next apply: the door waits for the lifecycle \
             operation of its member in flight, if any, to end, and declares the identity again"
        );
        let remaining = deadline.saturating_duration_since(Instant::now());
        match bridge
            .wait_member_lifecycle_settled(identity, remaining)
            .await
        {
            Ok(meerkat_mob::MemberLifecycleSettlement::Settled) => true,
            Ok(meerkat_mob::MemberLifecycleSettlement::NothingInFlight) => {
                !std::mem::replace(declared_again_unwaited, true)
            }
            Ok(meerkat_mob::MemberLifecycleSettlement::StillInFlight) => false,
            Err(error) => {
                tracing::debug!(
                    %identity,
                    %error,
                    "the door cannot wait for its member's lifecycle operation; Core's answer \
                     stands"
                );
                false
            }
        }
    }

    /// The composed build of each of `specs` ([`Self::compose_declared_build`]),
    /// in order, with `customizer` or the installed one, at most
    /// [`super::super::orchestrator::identity_restore_concurrency`] at once,
    /// with no lifecycle lock taken. `peers` are the identities each build
    /// names as its active peers.
    async fn compose_declared_builds(
        &self,
        specs: &[DurableAgentSpec],
        customizer: Option<&dyn AgentCustomizer>,
        peers: &[AgentIdentity],
    ) -> Vec<Result<AgentBuildDraft, IdentityRuntimeError>> {
        let installed = self.installed_agent_customizer().await;
        let Some(customizer) = customizer.or(installed.as_deref()) else {
            // Only customize_build consumes a copy of the fleet's peers and
            // edges. Plain seats need just their own drafts, in roster order.
            return specs
                .iter()
                .map(|spec| Ok(Self::base_build_draft(spec)))
                .collect();
        };
        self.compose_customized_drafts(
            specs,
            customizer,
            peers,
            super::super::orchestrator::identity_restore_concurrency(),
        )
        .await
    }

    async fn compose_customized_drafts(
        &self,
        specs: &[DurableAgentSpec],
        customizer: &dyn AgentCustomizer,
        peers: &[AgentIdentity],
        limit: usize,
    ) -> Vec<Result<AgentBuildDraft, IdentityRuntimeError>> {
        let managed_edges = self.desired_peer_edges.read().await.clone();
        // A customizer borrows one immutable view of the topology. Reuse its
        // vectors when the slot is free, even if an earlier draft still waits.
        let build = |index: usize, active_peers, managed_edges| async move {
            let spec = &specs[index];
            let context = AgentBuildContext {
                identity: spec.identity.clone(),
                active_peers,
                managed_edges,
                runtime_services: self.runtime_services(),
            };
            let draft = self
                .customize_declared_build(spec, customizer, &context)
                .await;
            (index, draft, context.active_peers, context.managed_edges)
        };
        let mut remaining = 0..specs.len();
        let mut running = stream::FuturesUnordered::new();
        for index in remaining.by_ref().take(limit) {
            running.push(build(index, peers.to_vec(), managed_edges.clone()));
        }
        let mut completed = Vec::with_capacity(specs.len());
        while let Some((index, draft, peers, edges)) = running.next().await {
            completed.push((index, draft));
            if let Some(next) = remaining.next() {
                running.push(build(next, peers, edges));
            }
        }
        // The caller zips these with the original specs, including refusals.
        completed.sort_unstable_by_key(|(index, _)| *index);
        completed.into_iter().map(|(_, draft)| draft).collect()
    }

    /// A roster pass's declaration of `specs` ([`Self::declare_roster`],
    /// the host's whole roster when `complete`), and each listed identity's
    /// restore outcome:
    /// - a member Core seated, kept, restamped or moved: `Resumed` on its
    ///   own session, or `Created` on a session the declaration started (a
    ///   fresh seat, a fresh life, a move to a fresh session), from one read
    ///   of Core's member history after the declaration; `Dormant` when no
    ///   binding reads;
    /// - an identity awaiting its held creation: `Dormant` when a held pass
    ///   in progress covers it (that pass creates it), and refused typed
    ///   (`HeldCompletionOwed`: it owes its host a held completion) otherwise;
    /// - an identity hosted on its first use: created through its host now
    ///   ([`HostedIdentities::CreateNow`]), or left `Dormant` for its first
    ///   use;
    /// - any other answer, and a refusal before Core was asked: `Refused`,
    ///   typed ([`Self::declared_answer_error`]).
    ///
    /// With `register`, each listed identity is registered with its spec,
    /// whatever Core answered for it. Each identity Core retired
    /// or removed because the complete roster does not list it leaves the
    /// registry. Without a session bridge there is no Core mob: each spec is
    /// registered (with `register`) and `Dormant`.
    pub(crate) async fn declare_roster_pass(
        &self,
        specs: &[DurableAgentSpec],
        complete: bool,
        register: bool,
        customizer: Option<&dyn AgentCustomizer>,
        hosted: HostedIdentities,
    ) -> RosterPassOutcomes {
        let Some(bridge) = self.bridge.clone() else {
            let mut outcomes = BTreeMap::new();
            for spec in specs {
                if register {
                    let lifecycle_lock = self.lifecycle_lock_for(&spec.identity).await;
                    let _lifecycle_guard = lifecycle_lock.lock().await;
                    self.register_locked(spec.clone()).await;
                }
                outcomes.insert(
                    spec.identity.clone(),
                    RestoreOutcome::Dormant {
                        draft: Self::base_build_draft(spec),
                    },
                );
            }
            return RosterPassOutcomes {
                outcomes,
                unlisted: BTreeMap::new(),
            };
        };
        // The sessions Core held the identities on before the declaration
        // (their last bindings, and the first-boot rows' sessions): a seat
        // on one of them resumes the identity, any other seat starts it.
        let before = self.sessions_held_before(specs).await;
        let mut declaration = self
            .declare_roster(
                &bridge,
                specs,
                complete,
                DeclarationLocks::Take,
                register,
                customizer,
            )
            .await;
        // The roster's listing registers each identity it lists, whatever
        // Core answered: an identity Core answered was registered in its
        // apply's step, and one refused before Core was asked (or whose
        // build could not be composed) is registered here with its listed
        // spec, so its views show it and its doors answer its refusal typed
        // (they declare it again) rather than not knowing it.
        if register {
            for spec in specs {
                if !matches!(declaration.outcomes.get(&spec.identity), Some(Ok(_))) {
                    let lifecycle_lock = self.lifecycle_lock_for(&spec.identity).await;
                    let _lifecycle_guard = lifecycle_lock.lock().await;
                    self.register_locked(spec.clone()).await;
                }
            }
            // A pending first-boot row of a listed identity now waits for its
            // carry-out, not for a roster.
            self.publish_first_boot_pending().await;
        }
        // The roster is registered: the runtime is composed. Every member
        // Core built held before now has its customizer tools published and
        // its hold released, and every later build of a registered identity
        // is prepared inline.
        self.compose_member_builds().await;
        // Core's member history after the declaration: one read serves every
        // identity of the pass. A read Core could not serve refuses, typed
        // and retryable, each identity whose outcome reads it: no outcome is
        // read off a history that could not be read.
        let after = self
            .core_view_history()
            .await
            .map_err(|error| error.to_string());
        let held_pass = self.held_create_pass();
        let mut outcomes = BTreeMap::new();
        let mut hosted_creates = Vec::new();
        for spec in specs {
            let identity = &spec.identity;
            let draft = declaration
                .composed
                .get(identity)
                .cloned()
                .unwrap_or_else(|| Self::base_build_draft(spec));
            let answer = declaration.outcomes.remove(identity).unwrap_or_else(|| {
                Err(IdentityRuntimeError::DeclarationNotApplied {
                    retryable: false,
                    detail: format!("Core answered no declaration of {identity}"),
                })
            });
            let unread = |detail: &str| {
                RestoreOutcome::Refused(Arc::new(
                    IdentityRuntimeError::IdentityHistoryUnavailable {
                        identity: identity.clone(),
                        detail: format!(
                            "reading Core's member history after the identity's declaration: {detail}"
                        ),
                    },
                ))
            };
            let outcome = match answer {
                Ok(
                    DeclaredIdentityAnswer::Seated { session_id, .. }
                    | DeclaredIdentityAnswer::Embodied { session_id, .. },
                ) => {
                    let minted = !before
                        .get(identity)
                        .is_some_and(|sessions| sessions.contains(&session_id));
                    match &after {
                        Ok(after) => member_outcome(after.as_ref(), identity, draft, minted),
                        Err(detail) => unread(detail.as_str()),
                    }
                }
                Ok(
                    DeclaredIdentityAnswer::FreshLife { .. }
                    | DeclaredIdentityAnswer::RoleRotated { .. },
                ) => match &after {
                    Ok(after) => member_outcome(after.as_ref(), identity, draft, true),
                    Err(detail) => unread(detail.as_str()),
                },
                Ok(
                    DeclaredIdentityAnswer::Kept
                    | DeclaredIdentityAnswer::Noted { .. }
                    | DeclaredIdentityAnswer::Restamped { .. }
                    | DeclaredIdentityAnswer::RoleMigrated { .. },
                ) => match &after {
                    Ok(after) => member_outcome(after.as_ref(), identity, draft, false),
                    Err(detail) => unread(detail.as_str()),
                },
                Ok(DeclaredIdentityAnswer::RecordedOnly) => RestoreOutcome::Dormant { draft },
                // An identity awaiting its held creation is the held pass's
                // to create when a held pass in progress covers it; with none,
                // it owes its host a held completion, the typed refusal below.
                Ok(DeclaredIdentityAnswer::AwaitingHeldCreation)
                    if held_pass.as_ref().is_some_and(|pass| pass.covers(identity)) =>
                {
                    RestoreOutcome::Dormant { draft }
                }
                // A candidate launch: Core declares nothing, and the identity
                // is deferred to the authoritative launch when the verdict
                // Core reports that launch would give changes its member.
                Ok(DeclaredIdentityAnswer::Refused {
                    refusal: meerkat_mob::DeclaredEntryRefusal::NonAuthoritative { would_be },
                }) => match &after {
                    Ok(after) => match self
                        .candidate_deferral(spec, would_be, after.as_ref())
                        .await
                    {
                        None => member_outcome(after.as_ref(), identity, draft, false),
                        Some(error) => {
                            self.record_wake_refusal(identity, &error).await;
                            RestoreOutcome::Refused(Arc::new(error))
                        }
                    },
                    Err(detail) => unread(detail.as_str()),
                },
                Ok(DeclaredIdentityAnswer::HostedOnFirstUse) => {
                    if hosted == HostedIdentities::CreateNow
                        && held_pass.as_ref().is_none_or(|pass| !pass.covers(identity))
                    {
                        hosted_creates.push(spec.clone());
                    }
                    RestoreOutcome::Dormant { draft }
                }
                Ok(answer) => match &after {
                    Ok(after) => {
                        let error = self
                            .declared_answer_error(identity, answer, after.as_ref())
                            .unwrap_or_else(|| {
                                IdentityRuntimeError::Internal(format!(
                                    "Core's answer for {identity} was mapped as a refusal"
                                ))
                            });
                        self.record_wake_refusal(identity, &error).await;
                        RestoreOutcome::Refused(Arc::new(error))
                    }
                    Err(detail) => unread(detail.as_str()),
                },
                Err(error) => {
                    self.record_wake_refusal(identity, &error).await;
                    RestoreOutcome::Refused(Arc::new(error))
                }
            };
            outcomes.insert(identity.clone(), outcome);
        }
        // An identity hosted on its first use is created through its host
        // now, by the default pass: at most the restore concurrency at once,
        // each under its own lifecycle lock.
        if !hosted_creates.is_empty() {
            let created = stream::iter(hosted_creates)
                .map(|spec| async move {
                    let result = self.create_hosted_member(&spec, customizer).await;
                    (spec.identity, result)
                })
                .buffer_unordered(super::super::orchestrator::identity_restore_concurrency())
                .collect::<Vec<_>>()
                .await;
            for (identity, result) in created {
                let outcome = match result {
                    Ok((binding, draft)) => RestoreOutcome::Created { binding, draft },
                    Err(error) => {
                        self.record_wake_refusal(&identity, &error).await;
                        RestoreOutcome::Refused(Arc::new(error))
                    }
                };
                outcomes.insert(identity, outcome);
            }
        }
        // An identity Core retired or removed because the complete roster
        // does not list it leaves the registry; one whose retirement failed
        // keeps its row, and the next complete roster retires it again.
        for (identity, answer) in &declaration.unlisted {
            match answer {
                UnlistedIdentityAnswer::Retired | UnlistedIdentityAnswer::Removed => {
                    self.forget_unlisted_registration(identity).await;
                }
                UnlistedIdentityAnswer::Failed { error } => tracing::warn!(
                    %identity,
                    %error,
                    "Core could not retire the member of an identity the roster no longer \
                     lists; the next complete roster retires it again"
                ),
                UnlistedIdentityAnswer::NotAdopted { reason } => tracing::info!(
                    %identity,
                    ?reason,
                    "Core left a legacy member the roster does not list as it is; the next \
                     complete roster decides it again"
                ),
            }
        }
        RosterPassOutcomes {
            outcomes,
            unlisted: declaration.unlisted,
        }
    }

    /// A door's declaration of `spec`'s identity, under the identity's
    /// lifecycle lock, which the caller holds: a one-identity partial
    /// roster ([`Self::declare_roster`]), whose build `customizer` (or the
    /// installed one) composes when Core's verdict builds a member. A
    /// declaration Core leaves to its next apply while a lifecycle operation
    /// of the identity's member is in flight is declared again once that
    /// operation ended, within [`DECLARED_APPLY_PENDING_WAIT`]. An
    /// identity Core answers hosted on its first use is created through its
    /// host here. Any answer that leaves no member to act on (a held role
    /// move, a held creation, a deferral, a refusal, a failure) is the
    /// door's typed refusal ([`Self::declared_answer_error`]), recorded for
    /// the views when it is final or held.
    ///
    /// `composed` is the build the caller's step composed for the identity's
    /// seat already, under the same lifecycle lock (a respawn's seat that
    /// Core's same-session step then did not serve): the declaration carries
    /// it from its first round, and the host is asked for no other.
    pub(crate) async fn declare_identity_locked(
        &self,
        spec: &DurableAgentSpec,
        customizer: Option<&dyn AgentCustomizer>,
        composed: Option<AgentBuildDraft>,
    ) -> Result<SeatOutcome, IdentityRuntimeError> {
        let identity = &spec.identity;
        let bridge = Arc::clone(self.core_bridge(identity)?);
        let before = self.sessions_held_before(std::slice::from_ref(spec)).await;
        let mut declaration = self
            .declare_roster_with(
                &bridge,
                std::slice::from_ref(spec),
                false,
                DeclarationLocks::Held,
                false,
                customizer,
                composed
                    .map(|draft| BTreeMap::from([(identity.clone(), draft)]))
                    .unwrap_or_default(),
            )
            .await;
        let draft = declaration
            .composed
            .remove(identity)
            .unwrap_or_else(|| Self::base_build_draft(spec));
        let answer = declaration.outcomes.remove(identity).unwrap_or_else(|| {
            Err(IdentityRuntimeError::DeclarationNotApplied {
                retryable: false,
                detail: format!("Core answered no declaration of {identity}"),
            })
        });
        self.door_seat(
            &bridge,
            spec,
            answer,
            before.get(identity),
            draft,
            customizer,
        )
        .await
    }

    /// A door's seat of `spec`'s identity from Core's `answer` for its
    /// declaration, under the identity's lifecycle lock, which the caller
    /// holds ([`Self::declare_identity_locked`]): `held_before` are the
    /// sessions Core held the identity on before the declaration, so a seat
    /// on another one started the identity, and `draft` is the build the
    /// declaration carried. An identity Core answers hosted on its first use
    /// is created through its host here; any answer that leaves no member to
    /// act on is the door's typed refusal ([`Self::declared_answer_error`]),
    /// recorded for the views when it is final or held.
    pub(super) async fn door_seat(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        spec: &DurableAgentSpec,
        answer: Result<DeclaredIdentityAnswer, IdentityRuntimeError>,
        held_before: Option<&BTreeSet<SessionId>>,
        draft: AgentBuildDraft,
        customizer: Option<&dyn AgentCustomizer>,
    ) -> Result<SeatOutcome, IdentityRuntimeError> {
        let identity = &spec.identity;
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.record_wake_refusal(identity, &error).await;
                return Err(error);
            }
        };
        match answer {
            DeclaredIdentityAnswer::Seated { session_id, .. }
            | DeclaredIdentityAnswer::Embodied { session_id, .. } => {
                let minted = !held_before.is_some_and(|sessions| sessions.contains(&session_id));
                Ok(SeatOutcome {
                    already_seated: false,
                    session_id: Some(session_id),
                    minted,
                    draft,
                })
            }
            DeclaredIdentityAnswer::FreshLife { session_id }
            | DeclaredIdentityAnswer::RoleRotated { session_id } => Ok(SeatOutcome {
                already_seated: false,
                session_id: Some(session_id),
                minted: true,
                draft,
            }),
            DeclaredIdentityAnswer::Restamped { .. }
            | DeclaredIdentityAnswer::RoleMigrated { .. } => Ok(SeatOutcome {
                already_seated: false,
                session_id: None,
                minted: false,
                draft,
            }),
            DeclaredIdentityAnswer::Kept
            | DeclaredIdentityAnswer::Noted { .. }
            | DeclaredIdentityAnswer::RecordedOnly => Ok(SeatOutcome {
                already_seated: true,
                session_id: None,
                minted: false,
                draft,
            }),
            DeclaredIdentityAnswer::HostedOnFirstUse => {
                let installed = self.installed_agent_customizer().await;
                let customizer = customizer.or(installed.as_deref());
                let peers = self.entries.read().await.keys().cloned().collect();
                let managed_edges = self.desired_peer_edges.read().await.clone();
                let draft = self
                    .compose_declared_build(spec, customizer, peers, managed_edges)
                    .await?;
                let binding = self
                    .create_hosted_member_locked(bridge, spec, &draft)
                    .await?;
                self.kick_lifecycle_projection();
                Ok(SeatOutcome {
                    already_seated: false,
                    session_id: binding.session_id,
                    minted: true,
                    draft,
                })
            }
            DeclaredIdentityAnswer::Refused {
                refusal: meerkat_mob::DeclaredEntryRefusal::NonAuthoritative { would_be },
            } => {
                let history = self.core_view_history().await.ok().flatten();
                match self
                    .candidate_deferral(spec, would_be, history.as_ref())
                    .await
                {
                    None => Ok(SeatOutcome {
                        already_seated: true,
                        session_id: None,
                        minted: false,
                        draft,
                    }),
                    Some(error) => {
                        self.record_wake_refusal(identity, &error).await;
                        Err(error)
                    }
                }
            }
            DeclaredIdentityAnswer::AwaitingHeldCreation
                if self
                    .held_create_pass()
                    .is_some_and(|pass| pass.covers(identity)) =>
            {
                Err(IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: None,
                    detail: "the identity awaits its held creation by the held bootstrap pass \
                             in progress"
                        .to_string(),
                })
            }
            answer => {
                let history = self.core_view_history().await.ok().flatten();
                let error = self
                    .declared_answer_error(identity, answer, history.as_ref())
                    .unwrap_or_else(|| {
                        IdentityRuntimeError::Internal(format!(
                            "Core's answer for {identity} was mapped as a refusal"
                        ))
                    });
                self.record_wake_refusal(identity, &error).await;
                Err(error)
            }
        }
    }

    /// The typed refusal of an answer that leaves no member to act on, read
    /// with Core's member history `history` where the refusal names a
    /// session; `None` for an answer that leaves a member (a seat, a kept or
    /// moved member) or nothing to refuse (an identity hosted on its first
    /// use, nothing declared).
    pub(super) fn declared_answer_error(
        &self,
        identity: &AgentIdentity,
        answer: DeclaredIdentityAnswer,
        history: Option<&meerkat_mob::MemberBindingHistory>,
    ) -> Option<IdentityRuntimeError> {
        let last_session = || {
            history.and_then(|history| {
                history
                    .last_binding(&crate::member_comms_id::roster_member_id_for_identity(
                        identity.as_str(),
                    ))
                    .and_then(|binding| binding.session_id().cloned())
            })
        };
        Some(match answer {
            DeclaredIdentityAnswer::Seated { .. }
            | DeclaredIdentityAnswer::Embodied { .. }
            | DeclaredIdentityAnswer::Kept
            | DeclaredIdentityAnswer::Restamped { .. }
            | DeclaredIdentityAnswer::RoleMigrated { .. }
            | DeclaredIdentityAnswer::RoleRotated { .. }
            | DeclaredIdentityAnswer::FreshLife { .. }
            | DeclaredIdentityAnswer::Noted { .. }
            | DeclaredIdentityAnswer::HostedOnFirstUse
            | DeclaredIdentityAnswer::RecordedOnly => return None,
            DeclaredIdentityAnswer::RoleMigrationHeld { from, to } => {
                // A migration this activation declared from another role
                // than the member's durable one does not describe this
                // member: the detail names it, so the host sees which
                // declaration was not applied and why.
                let declared_from = self
                    .bridge
                    .as_ref()
                    .and_then(|bridge| bridge.declared_role_migration(identity));
                let detail = match declared_from {
                    Some(declared) if declared != from => format!(
                        "declared role migration of {identity} from '{declared}' to '{to}' was \
                         not applied: the member's durable role is '{from}', not the declared \
                         predecessor role. Core holds the member under '{from}' and refuses \
                         its wakes until a roster declares the migration from '{from}' or \
                         restores the role"
                    ),
                    _ => format!(
                        "the roster moves {identity} from role '{from}' to '{to}', and this \
                         activation declared no migration from '{from}': Core holds the member \
                         under its previous role and refuses its wakes until a roster declares \
                         the migration or restores the role"
                    ),
                };
                match last_session() {
                    Some(session_id) => IdentityRuntimeError::WakeHeld {
                        identity: identity.clone(),
                        session_id,
                        hold: WakeHold::RoleMigrationNotApplied,
                        detail,
                    },
                    None => IdentityRuntimeError::DeclarationNotApplied {
                        retryable: false,
                        detail,
                    },
                }
            }
            DeclaredIdentityAnswer::AwaitingHeldCreation => {
                IdentityRuntimeError::HeldCompletionOwed {
                    identity: identity.clone(),
                }
            }
            DeclaredIdentityAnswer::PreparationPending => {
                IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: None,
                    detail: "the identity awaits its host's preparation".to_string(),
                }
            }
            DeclaredIdentityAnswer::BuildRequired => IdentityRuntimeError::DeclarationNotApplied {
                retryable: true,
                detail: format!(
                    "Core still asks for the composed build of {identity} after it was \
                     declared with one"
                ),
            },
            DeclaredIdentityAnswer::Deferred { reason } => {
                IdentityRuntimeError::IdentityWakeRetryable {
                    identity: identity.clone(),
                    session_id: None,
                    detail: format!(
                        "Core left the identity's declaration to its next apply: {reason}"
                    ),
                }
            }
            DeclaredIdentityAnswer::Refused { refusal } => match refusal {
                meerkat_mob::DeclaredEntryRefusal::HostAdopted => {
                    IdentityRuntimeError::IdentityHostAdopted {
                        identity: identity.clone(),
                    }
                }
                meerkat_mob::DeclaredEntryRefusal::NameHeldByWorker => {
                    IdentityRuntimeError::IdentityNameHeldByRawMember {
                        identity: identity.clone(),
                        member: crate::member_comms_id::roster_member_id_for_identity(
                            identity.as_str(),
                        )
                        .to_string(),
                        session_id: last_session(),
                    }
                }
                refusal => IdentityRuntimeError::DeclarationNotApplied {
                    retryable: false,
                    detail: format!("Core refused the declaration of {identity}: {refusal:?}"),
                },
            },
            DeclaredIdentityAnswer::Failed { error } => {
                let row = self.pending_first_boot_row_snapshot(identity);
                if let Some(refusal) = self.first_boot_resume_refusal(identity, &error) {
                    return Some(refusal);
                }
                // A build the host's launch refuses the same way every time
                // is final and typed.
                if let Some(reason) = deterministic_build_rejection_reason(&error) {
                    return Some(IdentityRuntimeError::HostRejectedBuild {
                        identity: identity.clone(),
                        reason,
                    });
                }
                // A refused resume is read on the session Core names for it
                // (a revival of the identity's archived session, a first-boot
                // row's session): a session Core refuses for good is the
                // identity's final typed refusal, never a retryable failure.
                let session = match &error {
                    BridgeError::ResumeRejected { session_id, .. } => Some(session_id.clone()),
                    _ => row.as_ref().map(|row| row.session().clone()),
                };
                classify_wake_failure(identity, session.as_ref(), error)
            }
        })
    }

    /// A first-boot `Resume` row of `identity`'s whose session Core holds
    /// no durable copy of, when Core's failure `error` says so: the row's
    /// own typed refusal (the identity is not seated on another session).
    fn first_boot_resume_refusal(
        &self,
        identity: &AgentIdentity,
        error: &BridgeError,
    ) -> Option<IdentityRuntimeError> {
        let row = self.pending_first_boot_row_snapshot(identity)?;
        let session_absent = matches!(
            error,
            BridgeError::ResumeRejected {
                kind: super::super::bridge::ResumeRejectionKind::Unavailable {
                    reason: meerkat_mob::error::SessionResumeUnavailableReason::Absent,
                },
                ..
            }
        );
        (matches!(row, FirstBootRow::Resume { .. }) && session_absent).then(|| {
            IdentityRuntimeError::FirstBootRowRefused {
                identity: identity.clone(),
                kind: row.kind(),
                manifest_session: row.session().clone(),
                core_session: None,
                detail: format!("Core holds no durable copy of session {}", row.session()),
            }
        })
    }

    /// Whether Core's answer `outcome` for `identity`'s declaration refuses
    /// it for good: Core seats no member of the identity's on it, and none
    /// stands until the host or an operator acts (a worker holds its name,
    /// the name is a removed entry's or one this build cannot read, the
    /// roster's declaration of it is malformed, its first-boot `Resume` row
    /// names a session Core holds no copy of, the host rejects its build
    /// every time). A host's adoption is not one (the identity's member is
    /// the host's to drive), nor is a candidate's report, a held, deferred
    /// or pending declaration, a failure a retry may clear, or a refusal
    /// before Core was asked.
    fn refuses_for_good(
        &self,
        identity: &AgentIdentity,
        outcome: &Result<DeclaredIdentityAnswer, IdentityRuntimeError>,
    ) -> bool {
        match outcome {
            Ok(DeclaredIdentityAnswer::Refused { refusal }) => !matches!(
                refusal,
                meerkat_mob::DeclaredEntryRefusal::HostAdopted
                    | meerkat_mob::DeclaredEntryRefusal::NonAuthoritative { .. }
            ),
            Ok(DeclaredIdentityAnswer::Failed { error }) => {
                self.first_boot_resume_refusal(identity, error).is_some()
                    || deterministic_build_rejection_reason(error).is_some()
            }
            Ok(_) | Err(_) => false,
        }
    }

    /// The note Core's answer `outcome` gives `identity`'s registration for
    /// the views ([`super::IdentityEntry::declaration_refused`]): whether
    /// Core refuses it for good ([`Self::refuses_for_good`]), or `None` for a
    /// refusal before Core was asked, which leaves the note as it was.
    fn refusal_note(
        &self,
        identity: &AgentIdentity,
        outcome: &Result<DeclaredIdentityAnswer, IdentityRuntimeError>,
    ) -> Option<bool> {
        outcome
            .is_ok()
            .then(|| self.refuses_for_good(identity, outcome))
    }

    /// Note Core's answer `outcome` for registered `identity`'s declaration
    /// for the views ([`super::IdentityEntry::declaration_refused`]): set
    /// while Core refuses it for good ([`Self::refuses_for_good`]), cleared
    /// by any other answer Core gives. A refusal before Core was asked
    /// leaves the note as it was. A registration notes the answer in its own
    /// write instead ([`Self::refusal_note`]).
    pub(super) async fn note_declaration_answer(
        &self,
        identity: &AgentIdentity,
        outcome: &Result<DeclaredIdentityAnswer, IdentityRuntimeError>,
    ) {
        let Some(refused) = self.refusal_note(identity, outcome) else {
            return;
        };
        // Only a change is written: every write wakes the completion
        // waiters, and an unchanged note changes no view.
        let unchanged = self
            .entries
            .read()
            .await
            .get(identity)
            .is_none_or(|entry| entry.declaration_refused == refused);
        if unchanged {
            return;
        }
        if let Some(entry) = self.entries.write().await.get_mut(identity) {
            entry.declaration_refused = refused;
        }
    }

    /// Why a candidate launch defers `spec`'s identity to the authoritative
    /// launch, when Core refused its declaration because this composition is
    /// not authoritative: Core's `would_be`, the verdict an authoritative
    /// composition gives the same declaration over the same state, projected
    /// onto the change that launch would make of the identity's member
    /// ([`super::candidate_deferral_of`]). `None` when it would change
    /// nothing: Core keeps the member (and no pending first-boot `Fresh` row
    /// starts its fresh life), or leaves the identity as it is. An owed seat
    /// takes the session its pending first-boot row names, a fresh one, or
    /// the identity's stored session, which Core holds or lost (read from
    /// Core's member history `history`); a verdict the authoritative launch
    /// refuses is the same typed refusal here, a role move this activation
    /// declared no migration for held (`WakeHeld`). Core decides the verdict
    /// of a member a host seated before identity entries existed on the
    /// basis that launch's adoption of it would give.
    /// A first-boot row Core's history shows done settles in memory only: a
    /// candidate leaves the manifest as it found it.
    async fn candidate_deferral(
        &self,
        spec: &DurableAgentSpec,
        would_be: meerkat_mob::DeclaredEntryVerdict,
        history: Option<&meerkat_mob::MemberBindingHistory>,
    ) -> Option<IdentityRuntimeError> {
        use meerkat_mob::DeclaredEntryVerdict as Verdict;
        let identity = &spec.identity;
        let deferred = |operation: &'static str| IdentityRuntimeError::InvalidState {
            identity: identity.clone(),
            state: IdentityLifecycleState::Dormant,
            operation,
        };
        let member = crate::member_comms_id::roster_member_id_for_identity(identity.as_str());
        let last = history.and_then(|history| history.last_binding(&member));
        let own = last.filter(|binding| binding_spawned_for_identity(binding, identity));
        let row = self
            .pending_first_boot_row_snapshot(identity)
            .filter(|row| match history.map(|history| row.state_in(history)) {
                Some(FirstBootRowState::Done) => {
                    self.settle_first_boot_row_in_memory(identity);
                    false
                }
                // Refused before Core was asked; never reaches here.
                Some(FirstBootRowState::Contradicted { .. }) => false,
                Some(FirstBootRowState::ToDo) | None => true,
            });
        match would_be {
            Verdict::Kept => matches!(row, Some(FirstBootRow::Fresh { .. }))
                .then(|| first_boot_fresh_pending(identity)),
            Verdict::SeatOwed => Some(match row {
                Some(FirstBootRow::Resume { .. }) => deferred(CANDIDATE_RESUME_MEMBER),
                Some(FirstBootRow::Fresh { .. }) => deferred(CANDIDATE_CREATE_MEMBER),
                None => {
                    let Some(binding) = own else {
                        return Some(deferred(CANDIDATE_CREATE_MEMBER));
                    };
                    if *binding.role() != spec.profile {
                        return Some(deferred(CANDIDATE_MOVE_ROLE));
                    }
                    let Some(session) = binding.session_id() else {
                        return Some(deferred(CANDIDATE_CREATE_MEMBER));
                    };
                    let bridge = self.bridge.as_ref()?;
                    match bridge.durable_session_held(session).await {
                        Ok(true) => deferred(CANDIDATE_RESUME_MEMBER),
                        Ok(false) => deferred(CANDIDATE_FRESH_SESSION),
                        Err(error) => IdentityRuntimeError::Internal(format!(
                            "candidate launch: whether Core holds the stored session {session} \
                             of {identity} could not be read: {error}"
                        )),
                    }
                }
            }),
            Verdict::HostedOnFirstUse
            | Verdict::AwaitHeldCreation
            | Verdict::PreparationPending => Some(deferred(CANDIDATE_CREATE_MEMBER)),
            Verdict::RoleMigrate | Verdict::RoleRotate => Some(deferred(CANDIDATE_MOVE_ROLE)),
            Verdict::RuntimeModeRestamp => Some(deferred(CANDIDATE_RESUME_MEMBER)),
            Verdict::RoleMigrationHeld => Some(
                role_migration_held(identity, &spec.profile, last)
                    .unwrap_or_else(|| deferred(CANDIDATE_MOVE_ROLE)),
            ),
            Verdict::LifecycleInFlight => Some(IdentityRuntimeError::IdentityWakeRetryable {
                identity: identity.clone(),
                session_id: None,
                detail: "a lifecycle operation of the identity's member is in flight: the \
                         authoritative launch leaves the identity's declaration to its next \
                         apply"
                    .to_string(),
            }),
            Verdict::RecordOnly => None,
            Verdict::NameHeldByWorker => Some(IdentityRuntimeError::IdentityNameHeldByRawMember {
                identity: identity.clone(),
                member: member.to_string(),
                session_id: last.and_then(|binding| binding.session_id().cloned()),
            }),
            Verdict::HostAdopted => Some(IdentityRuntimeError::IdentityHostAdopted {
                identity: identity.clone(),
            }),
        }
    }

    /// The sessions Core held each of `specs`' identities on before a
    /// declaration: the identity's last binding's session, and its pending
    /// first-boot `Resume` row's session. Empty for an identity whose
    /// history does not read.
    pub(super) async fn sessions_held_before(
        &self,
        specs: &[DurableAgentSpec],
    ) -> BTreeMap<AgentIdentity, BTreeSet<SessionId>> {
        let history = self.core_view_history().await.ok().flatten();
        let rows = if self.load_first_boot_manifest().await.is_ok() {
            self.pending_first_boot_rows_snapshot()
        } else {
            BTreeMap::new()
        };
        specs
            .iter()
            .map(|spec| {
                let identity = &spec.identity;
                let mut sessions = BTreeSet::new();
                if let Some(session) = history.as_ref().and_then(|history| {
                    history
                        .last_binding(&crate::member_comms_id::roster_member_id_for_identity(
                            identity.as_str(),
                        ))
                        .and_then(|binding| binding.session_id().cloned())
                }) {
                    sessions.insert(session);
                }
                if let Some(FirstBootRow::Resume { session, .. }) = rows.get(identity) {
                    sessions.insert(session.clone());
                }
                (identity.clone(), sessions)
            })
            .collect()
    }

    /// Create `spec`'s member through its host (Core's ordinary create, with
    /// the entry's custody), for an identity Core answered hosted on its
    /// first use: its build is composed with no lifecycle lock held, and the
    /// create runs under the identity's lifecycle lock. Answers the binding
    /// Core created and the build.
    async fn create_hosted_member(
        &self,
        spec: &DurableAgentSpec,
        customizer: Option<&dyn AgentCustomizer>,
    ) -> Result<(MemberRuntimeBinding, AgentBuildDraft), IdentityRuntimeError> {
        let identity = &spec.identity;
        let bridge = Arc::clone(self.core_bridge(identity)?);
        let installed = self.installed_agent_customizer().await;
        let customizer = customizer.or(installed.as_deref());
        let peers = self.entries.read().await.keys().cloned().collect();
        let managed_edges = self.desired_peer_edges.read().await.clone();
        let draft = self
            .compose_declared_build(spec, customizer, peers, managed_edges)
            .await?;
        let binding = {
            let lifecycle_lock = self.lifecycle_lock_for(identity).await;
            let _lifecycle_guard = lifecycle_lock.lock().await;
            self.create_hosted_member_locked(&bridge, spec, &draft)
                .await?
        };
        self.kick_lifecycle_projection();
        self.settle_successful_wake(identity).await;
        Ok((binding, draft))
    }

    /// The create of [`Self::create_hosted_member`] under the identity's
    /// lifecycle lock, which the caller holds: the build `draft` is the
    /// one its seat's `after_create` reports.
    ///
    /// The host's own creation carries out the identity's pending first-boot
    /// `Resume` row, which Core's declared apply leaves to the host for an
    /// identity hosted on its first use: the member is created on the row's
    /// session ([`SessionBridge::resume_session`]), its history kept, and the
    /// row is settled. A session Core holds no durable copy of is the row's
    /// typed refusal ([`IdentityRuntimeError::FirstBootRowRefused`]), and
    /// nothing is created in its place.
    async fn create_hosted_member_locked(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, IdentityRuntimeError> {
        let identity = &spec.identity;
        refuse_runtime_plane_creation(identity)?;
        let resume_row = match self.pending_first_boot_row_snapshot(identity) {
            Some(FirstBootRow::Resume { session, .. }) => Some(session),
            Some(FirstBootRow::Fresh { .. }) | None => None,
        };
        let binding = match resume_row.as_ref() {
            Some(session) => {
                self.resume_hosted_member_on_row(bridge, spec, draft, session)
                    .await
            }
            None => bridge
                .create_session(identity, spec, draft)
                .await
                .map_err(|error| match deterministic_build_rejection_reason(&error) {
                    Some(reason) => IdentityRuntimeError::HostRejectedBuild {
                        identity: identity.clone(),
                        reason,
                    },
                    None => {
                        IdentityRuntimeError::Internal(format!("bridge create_session: {error}"))
                    }
                }),
        };
        match binding
            .as_ref()
            .ok()
            .and_then(|binding| binding.session_id.as_ref())
        {
            Some(session) => self.bind_lifecycle_build(identity, session),
            None => self.forget_lifecycle_build(identity),
        }
        if resume_row.is_some() && binding.is_ok() {
            self.settle_first_boot_row_in_memory(identity);
            self.rewrite_first_boot_manifest().await;
            self.publish_first_boot_pending().await;
        }
        binding
    }

    /// The hosted create of `spec`'s identity on its pending first-boot
    /// `Resume` row's `session` ([`Self::create_hosted_member_locked`]),
    /// with the role migration this activation declared for it.
    async fn resume_hosted_member_on_row(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
        session: &SessionId,
    ) -> Result<MemberRuntimeBinding, IdentityRuntimeError> {
        let identity = &spec.identity;
        let resume_from_role = bridge.declared_role_migration(identity);
        match bridge
            .resume_session(identity, spec, draft, session, resume_from_role.as_ref())
            .await
        {
            Ok(ResumeSessionOutcome::Resumed {
                session_id,
                agent_runtime_id,
            }) => Ok(MemberRuntimeBinding {
                agent_runtime_id,
                session_id: Some(session_id),
            }),
            Ok(other) => Err(IdentityRuntimeError::Internal(format!(
                "the hosted create of {identity} on its first-boot session {session} left a \
                 member that is not resumed: {other:?}"
            ))),
            Err(error) => Err(self
                .first_boot_resume_refusal(identity, &error)
                .unwrap_or_else(|| match deterministic_build_rejection_reason(&error) {
                    Some(reason) => IdentityRuntimeError::HostRejectedBuild {
                        identity: identity.clone(),
                        reason,
                    },
                    None => classify_wake_failure(identity, Some(session), error),
                })),
        }
    }

    /// Drop the registration of an identity Core retired or removed because
    /// a complete roster no longer lists it, under its lifecycle lock.
    async fn forget_unlisted_registration(&self, identity: &AgentIdentity) {
        let lifecycle_lock = self.lifecycle_lock_for(identity).await;
        let _lifecycle_guard = lifecycle_lock.lock().await;
        self.event_channels.write().await.remove(identity);
        let mut entries = self.entries.write().await;
        entries.remove(identity);
        entries.note_registration(identity);
    }

    /// The rows of the first-boot manifest still to carry out, by identity.
    pub(super) fn pending_first_boot_rows_snapshot(&self) -> BTreeMap<AgentIdentity, FirstBootRow> {
        match &*self
            .first_boot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            FirstBootRows::Pending { rows, .. } => rows.clone(),
            _ => BTreeMap::new(),
        }
    }

    /// Record `spec` as its identity's registration: a new or replaced
    /// entry, or an update of a registered one, with Core's answer noted for
    /// the views in the same write when `declaration_refused` is `Some`
    /// ([`Self::refusal_note`]); `None` keeps the note.
    async fn record_registration(
        &self,
        spec: DurableAgentSpec,
        registration: Registration,
        declaration_refused: Option<bool>,
    ) -> Result<(), IdentityRuntimeError> {
        match registration {
            Registration::Register => {
                self.register_locked_noting(spec, declaration_refused).await;
                Ok(())
            }
            Registration::Update => {
                self.update_spec_locked_noting(spec, declaration_refused)
                    .await
            }
        }
    }

    /// Read what a declaration of `specs` carries ([`DeclarationInputs`]),
    /// with no lifecycle lock held. `Err` refuses the whole declaration with
    /// nothing asked of Core: the lifecycle projection could not be prepared
    /// while no cursor is stored, the first-boot manifest cannot be read, or
    /// Core's member history cannot be read to tell a listed row's state.
    pub(super) async fn declaration_inputs(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
    ) -> Result<DeclarationInputs, IdentityRuntimeError> {
        // The lifecycle projection's cursor is read before Core is asked,
        // so each seat the declaration journals is projected. While no
        // cursor is stored and none can be started, nothing is asked: a seat
        // Core committed before the cursor would lie behind it, and its
        // `after_create` would never be told.
        match self.prepare_lifecycle_projection().await {
            Ok(()) => {}
            Err(unprepared) if unprepared.cursor_stored() => {
                tracing::warn!(
                    error = %unprepared,
                    "the lifecycle projection could not be prepared; the declaration goes ahead \
                     past its stored cursor, and is projected once a preparation gets through"
                );
            }
            Err(unprepared) => {
                return Err(IdentityRuntimeError::DeclarationNotApplied {
                    retryable: true,
                    detail: format!(
                        "the lifecycle projection's cursor could not be read or started \
                         ({unprepared})"
                    ),
                });
            }
        }
        // An unreadable manifest refuses the declaration: which identities
        // it covers is unknown.
        self.load_first_boot_manifest().await?;
        let rows = self.pending_first_boot_rows_snapshot();
        let listed: Vec<(AgentIdentity, FirstBootRow)> = specs
            .iter()
            .filter_map(|spec| {
                rows.get(&spec.identity)
                    .map(|row| (spec.identity.clone(), row.clone()))
            })
            .collect();
        let mut first_boot = BTreeMap::new();
        let mut refused = BTreeMap::new();
        let mut rows_settled = false;
        if !listed.is_empty() {
            let history = bridge.member_binding_history().await.map_err(|error| {
                IdentityRuntimeError::MemberHistoryUnavailable {
                    detail: format!(
                        "reading Core's member history to carry out first-boot rows: {error}"
                    ),
                }
            })?;
            for (identity, row) in listed {
                match first_boot_row_carry(&identity, &row, &history) {
                    FirstBootRowCarry::Request(request) => {
                        first_boot.insert(identity, request);
                    }
                    FirstBootRowCarry::Settled => {
                        self.settle_first_boot_row_in_memory(&identity);
                        rows_settled = true;
                    }
                    FirstBootRowCarry::Refused(error) => {
                        refused.insert(identity, error);
                    }
                }
            }
        }
        // The host's hold: an identity the host asked to hold in this
        // process, or one a held pass in progress covers, is declared held,
        // and Core decides (an identity it never created awaits its held
        // creation).
        let held_pass = self.held_create_pass();
        let held = specs
            .iter()
            .map(|spec| &spec.identity)
            .filter(|identity| {
                self.host_holds(identity)
                    || held_pass.as_ref().is_some_and(|pass| pass.covers(identity))
            })
            .cloned()
            .collect();
        Ok(DeclarationInputs {
            first_boot,
            held,
            refused,
            rows_settled,
        })
    }

    /// Declare `specs` in Core's mob as one roster, the host's whole roster
    /// when `complete` (Core then unlists each identity it holds declared
    /// that the roster does not list), with `inputs` and, for each identity
    /// in `composed`, its composed build; the others declare their
    /// lifecycle facts only. Called under the declared identities' lifecycle
    /// locks, which the caller holds until it has recorded what the answers
    /// register. `Err` when Core answered none of them
    /// ([`IdentityRuntimeError::DeclarationNotApplied`]).
    pub(super) async fn apply_declaration(
        &self,
        bridge: &Arc<dyn SessionBridge>,
        specs: &[DurableAgentSpec],
        inputs: DeclarationInputs,
        composed: &BTreeMap<AgentIdentity, AgentBuildDraft>,
        complete: bool,
    ) -> Result<AppliedDeclaration, IdentityRuntimeError> {
        let DeclarationInputs {
            first_boot,
            held,
            refused,
            rows_settled: mut settled,
        } = inputs;
        // A complete roster lists every identity it declares, and Core
        // unlists the rest: an identity refused here is declared to no one,
        // so the roster is applied as a partial one instead, and nothing is
        // unlisted until no listed identity is refused.
        let complete = if complete && !refused.is_empty() {
            tracing::warn!(
                refused = refused.len(),
                "identities of the complete roster were refused before Core was asked; the \
                 roster is applied as a partial one and unlists nothing this time"
            );
            false
        } else {
            complete
        };
        // A runtime-plane identity (`_system`) is never a member of Core's
        // mob: it is refused typed before Core is asked. No declaration ever
        // names it, so it is never an entry Core holds, and a complete roster
        // that lists it still unlists what it no longer lists.
        let reserved: BTreeMap<AgentIdentity, IdentityRuntimeError> = specs
            .iter()
            .filter_map(|spec| {
                refuse_runtime_plane_creation(&spec.identity)
                    .err()
                    .map(|error| (spec.identity.clone(), error))
            })
            .collect();
        let declared = specs
            .iter()
            .filter(|spec| {
                !refused.contains_key(&spec.identity) && !reserved.contains_key(&spec.identity)
            })
            .map(|spec| {
                let declared = match composed.get(&spec.identity) {
                    Some(draft) => DeclaredIdentity::composed(spec.clone(), draft.clone()),
                    None => DeclaredIdentity::facts_only(spec.clone()),
                };
                declared.with_held_creation(held.contains(&spec.identity))
            });
        let mut roster = if complete {
            DeclaredRosterRequest::complete(declared)
        } else {
            DeclaredRosterRequest::partial(declared)
        };
        for (identity, request) in first_boot {
            if !refused.contains_key(&identity) && !reserved.contains_key(&identity) {
                roster = roster.with_first_boot_request(identity, request);
            }
        }
        let mut outcomes: BTreeMap<_, _> = refused
            .into_iter()
            .chain(reserved)
            .map(|(identity, error)| (identity, Err(error)))
            .collect();
        // A partial roster with nothing left to declare asks Core nothing; a
        // complete one is applied even then, so Core unlists what it no
        // longer lists.
        if roster.identities.is_empty() && !complete {
            return Ok(AppliedDeclaration {
                outcomes,
                unlisted: BTreeMap::new(),
                bound: Vec::new(),
                rows_settled: settled,
            });
        }
        // A first-boot `Fresh` row is the identity's reset while the
        // directory was stopped: Core's rotation of it owes a reset's side
        // effects, so the reset is recorded before Core is asked, as the
        // reset verb records its own, with the head of Core's journal the
        // step read first. A candidate launch, which Core declares nothing
        // for, records nothing.
        let mut fresh_resets = Vec::new();
        for (identity, request) in &roster.first_boot_requests {
            if self.is_candidate_launch()
                || !matches!(request, meerkat_mob::FirstBootRequest::Fresh)
            {
                continue;
            }
            match self.prepare_fresh_reset(identity).await {
                Ok(reset) => {
                    // The round that carries the identity's build is the one
                    // Core can carry the reset out in: a compaction
                    // projection the session still owes is settled before
                    // Core is asked, and its batch waits for the reset's
                    // retirement.
                    if composed.contains_key(identity) {
                        self.settle_owed_compaction_for_retirement(
                            identity,
                            reset.retiring.as_ref(),
                        )
                        .await;
                    }
                    fresh_resets.push(reset);
                }
                Err(error) => {
                    // Nothing was asked of Core: every reset this
                    // declaration recorded is taken back.
                    for reset in fresh_resets {
                        self.abandon_lifecycle_retirement(reset.retiring).await;
                    }
                    return Err(error);
                }
            }
        }
        let resetting = fresh_resets
            .iter()
            .map(|reset| reset.identity.clone())
            .collect::<BTreeSet<_>>();
        let owing = self
            .settle_owed_compactions_of_declaration(&roster, composed, &resetting)
            .await;
        let answer = match bridge.apply_declared_roster(roster).await {
            Ok(answer) => answer,
            Err(error) => {
                self.settle_fresh_resets(fresh_resets, &BTreeSet::new())
                    .await;
                self.hand_back_owed_compactions(owing).await;
                return Err(declaration_not_applied(error));
            }
        };
        self.settle_fresh_resets(fresh_resets, &answer.first_boot_requests_carried_out)
            .await;
        self.hand_back_owed_compactions(owing).await;
        // The rows Core carried out leave the manifest; Core ended their
        // first-boot preparation in the step that carried them out.
        for identity in &answer.first_boot_requests_carried_out {
            self.settle_first_boot_row_in_memory(identity);
            settled = true;
        }
        let mut bound = Vec::new();
        let answers = answer.identities.into_iter().map(|(identity, declared)| {
            // A seat tells the build its customizer composed for it to the
            // `after_create` the lifecycle projection reports; any other
            // answer seated nothing from it.
            match declared.bound_session() {
                Some(session) => {
                    self.bind_lifecycle_build(&identity, session);
                    bound.push(identity.clone());
                }
                None => self.forget_lifecycle_build(&identity),
            }
            (identity, Ok(declared))
        });
        // The bridge returns sorted answers. Build the map in one pass on
        // the common path with no local refusal to merge.
        if outcomes.is_empty() {
            outcomes = answers.collect();
        } else {
            outcomes.extend(answers);
        }
        // Check the borrowed name first. Only a missing answer needs an owned key.
        for spec in specs {
            if !outcomes.contains_key(&spec.identity) {
                outcomes.insert(
                    spec.identity.clone(),
                    Err(IdentityRuntimeError::DeclarationNotApplied {
                        retryable: false,
                        detail: format!("Core answered no declaration of {}", spec.identity),
                    }),
                );
            }
        }
        Ok(AppliedDeclaration {
            outcomes,
            unlisted: answer.unlisted,
            bound,
            rows_settled: settled,
        })
    }

    /// Record the reset a first-boot `Fresh` row of `identity` owes, before
    /// the declaration that carries the row asks Core
    /// ([`Self::apply_declaration`]): the head of Core's journal, the fact
    /// the rotation journals first, and the retirement record, as the reset
    /// verb records them.
    async fn prepare_fresh_reset(
        &self,
        identity: &AgentIdentity,
    ) -> Result<FreshReset, IdentityRuntimeError> {
        let asked_after = self.lifecycle_journal_head(identity).await?;
        let last = self.core_last_binding(identity).await?;
        let first = super::lifecycle_projection::StepFirstFact::of(last.as_ref());
        let retiring = self
            .prepare_lifecycle_retirement_of(
                identity,
                last,
                crate::runtime::LifecycleEffectVerb::Reset,
                asked_after,
            )
            .await?;
        Ok(FreshReset {
            identity: identity.clone(),
            retiring,
            asked_after,
            first,
        })
    }

    /// Settle, before a declaration asks Core, the compaction projections
    /// owed by each session `roster` may end besides its first-boot resets
    /// (`resetting`, which settle their own): the session of an identity a
    /// complete roster no longer lists, whose member Core's seal retires
    /// (one this process registered, or one Core's members name that the
    /// roster dropped while the process was down), and that of an identity
    /// declared with its build (`composed`) under another role than its
    /// live member's, which Core moves to a fresh session. Only the
    /// identity's own member is settled (an identity-first spawn made it),
    /// and nothing of an identity a host adopted. What a settle answers
    /// waits for that incarnation's retirement. Answers each incarnation
    /// something was kept for, with the session it was on
    /// ([`Self::hand_back_owed_compactions`]).
    async fn settle_owed_compactions_of_declaration(
        &self,
        roster: &DeclaredRosterRequest,
        composed: &BTreeMap<AgentIdentity, AgentBuildDraft>,
        resetting: &BTreeSet<AgentIdentity>,
    ) -> Vec<(AgentIdentity, u64, Option<SessionId>)> {
        let distills = match self.agent_memory.read().await.as_ref() {
            Some(memory) => memory.distills(),
            None => false,
        };
        if !distills || self.is_candidate_launch() {
            return Vec::new();
        }
        let declared = roster
            .identities
            .iter()
            .map(|declared| (declared.spec.identity.clone(), &declared.spec))
            .collect::<BTreeMap<_, _>>();
        let mut candidates = declared
            .iter()
            .filter(|(identity, _)| {
                composed.contains_key(*identity) && !resetting.contains(*identity)
            })
            .map(|(identity, spec)| (identity.clone(), Some(&spec.profile)))
            .collect::<Vec<_>>();
        if roster.complete {
            let mut unlisted = self
                .entries
                .read()
                .await
                .keys()
                .filter(|identity| !declared.contains_key(*identity))
                .cloned()
                .collect::<BTreeSet<_>>();
            // Core's members the roster materialized, or Meta 0.9.3
            // labelled, that it no longer lists, though this process never
            // registered them: the roster dropped them while it was down.
            let desired = declared
                .iter()
                .map(|(identity, spec)| (identity.clone(), (*spec).clone()))
                .collect::<BTreeMap<_, _>>();
            match self.core_unlisted_durable_members(&desired).await {
                Ok(members) => unlisted.extend(members),
                Err(error) => tracing::warn!(
                    %error,
                    "Core's durable identity members could not be read; the declaration settles \
                     the owed compaction projections of the unlisted identities this process \
                     registered only"
                ),
            }
            unlisted.extend(self.core_unlisted_labelled_members(&desired).await);
            candidates.extend(unlisted.into_iter().map(|identity| (identity, None)));
        }
        let mut owing = Vec::new();
        for (identity, profile) in candidates {
            // The identity's own live incarnation, as the unlisting's
            // retirement hook reads it ([`Self::keep_unlisting_incarnations`]):
            // a member a host made directly on the mob under the identity's
            // member id is not the identity's.
            let Ok(Some(binding)) = self.core_last_binding(&identity).await else {
                continue;
            };
            if !binding.is_live()
                || !binding_spawned_for_identity(&binding, &identity)
                || profile.is_some_and(|profile| profile == binding.role())
            {
                continue;
            }
            // An identity a host adopted is read-only to Meta.
            if !self.compile_may_act_on(&identity).await.unwrap_or(false) {
                continue;
            }
            let generation = binding.generation().get();
            if self
                .settle_owed_compaction_of_incarnation(&identity, generation)
                .await
            {
                owing.push((identity, generation, binding.session_id().cloned()));
            }
        }
        owing
    }

    /// What [`Self::settle_owed_compactions_of_declaration`] kept, once
    /// Core answered the declaration (or refused it): an incarnation whose
    /// identity Core still holds live on the same session was not ended, so
    /// its session goes on and what was kept is handed back
    /// ([`Self::hand_back_owed_compaction`]); an ended one's retirement
    /// harvests it.
    async fn hand_back_owed_compactions(
        &self,
        owing: Vec<(AgentIdentity, u64, Option<SessionId>)>,
    ) {
        for (identity, generation, session) in owing {
            let goes_on = matches!(
                self.core_last_binding(&identity).await,
                Ok(Some(binding)) if binding.is_live() && binding.session_id() == session.as_ref()
            );
            if goes_on {
                self.hand_back_owed_compaction(&identity, generation, false)
                    .await;
            }
        }
    }

    /// What the resets a declaration recorded for its first-boot `Fresh`
    /// rows (`resets`) leave once Core answered: a row Core carried out
    /// (`carried_out`) settles its record, which the rotation's retirement
    /// reads; one it did not carry out keeps its record while the rotation
    /// may have reached Core (Core finishes it, and its end owes the reset's
    /// side effects), and takes it back otherwise.
    async fn settle_fresh_resets(
        &self,
        resets: Vec<FreshReset>,
        carried_out: &BTreeSet<AgentIdentity>,
    ) {
        for reset in resets {
            if carried_out.contains(&reset.identity) {
                self.settle_lifecycle_retirement(reset.retiring).await;
            } else if self
                .lifecycle_step_reach(&reset.identity, reset.asked_after, reset.first)
                .await
                == super::lifecycle_projection::StepReach::NotReached
            {
                self.abandon_lifecycle_retirement(reset.retiring).await;
            }
        }
    }

    /// What a declaration settles once the declared identities' lifecycle
    /// locks are released: the lifecycle projection reads Core's journal,
    /// the manifest drops the settled rows, and each identity Core bound to
    /// a session settles its views as a wake does.
    pub(super) async fn finish_declaration(&self, bound: &[AgentIdentity], rows_settled: bool) {
        self.kick_lifecycle_projection();
        if rows_settled {
            // Test seam: the window between the rows' settle in memory and
            // the manifest rewrite.
            #[cfg(test)]
            {
                let hook = self
                    .first_boot_batch_hook
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                if let Some(hook) = hook {
                    hook().await;
                }
            }
            self.rewrite_first_boot_manifest().await;
            self.publish_first_boot_pending().await;
        }
        for identity in bound {
            self.settle_successful_wake(identity).await;
        }
    }

    /// The member build a declaration of `spec` carries when Core needs it
    /// ([`super::super::bridge::DeclaredIdentityBuild::Composed`]): the
    /// host's `customize_build` of the spec's base draft with the runtime's
    /// real context, whose customizer tools are published into the
    /// identity's stable dispatcher and whose `after_create` the lifecycle
    /// projection tells once it reaches the seat. With no customizer it is
    /// the base draft. Built with no lifecycle lock held: the customizer may
    /// call into other identities.
    pub(super) async fn compose_declared_build(
        &self,
        spec: &DurableAgentSpec,
        customizer: Option<&dyn AgentCustomizer>,
        active_peers: Vec<AgentIdentity>,
        managed_edges: Vec<ManagedPeerEdge>,
    ) -> Result<AgentBuildDraft, IdentityRuntimeError> {
        let Some(customizer) = customizer else {
            return Ok(Self::base_build_draft(spec));
        };
        let context = AgentBuildContext {
            identity: spec.identity.clone(),
            active_peers,
            managed_edges,
            runtime_services: self.runtime_services(),
        };
        self.customize_declared_build(spec, customizer, &context)
            .await
    }

    async fn customize_declared_build(
        &self,
        spec: &DurableAgentSpec,
        customizer: &dyn AgentCustomizer,
        context: &AgentBuildContext,
    ) -> Result<AgentBuildDraft, IdentityRuntimeError> {
        let mut draft = Self::base_build_draft(spec);
        let identity = &spec.identity;
        let cancelled = || {
            IdentityRuntimeError::Internal(format!(
                "the member build of {identity} was cancelled during shutdown before it ran"
            ))
        };
        let mut shutdown = self.foreground_cancel.subscribe();
        if *shutdown.borrow() {
            return Err(cancelled());
        }
        let result = {
            let customize = customizer.customize_build(context, spec, &mut draft);
            tokio::pin!(customize);
            tokio::select! {
                result = &mut customize => result,
                changed = shutdown.changed() => {
                    if changed.is_ok() && *shutdown.borrow() {
                        return Err(cancelled());
                    }
                    customize.await
                }
            }
        };
        match result {
            Ok(()) => {
                self.publish_customizer_tools(identity, &mut draft).await;
                self.note_lifecycle_build(identity, self.session_created_context(spec, &draft));
                Ok(draft)
            }
            Err(super::super::types::CustomizerError::ToolArtifactRefused(refusal)) => {
                Err(IdentityRuntimeError::ToolArtifactRefused(refusal))
            }
            Err(error) => Err(IdentityRuntimeError::Internal(format!(
                "customizer: {error}"
            ))),
        }
    }
}

/// The restore outcome of a member Core holds after a declaration: its
/// binding from Core's member history `history`, `Created` on a session the
/// declaration started (`minted`) and `Resumed` otherwise; `Dormant` when no
/// live binding reads.
fn member_outcome(
    history: Option<&meerkat_mob::MemberBindingHistory>,
    identity: &AgentIdentity,
    draft: AgentBuildDraft,
    minted: bool,
) -> RestoreOutcome {
    let binding = history.and_then(|history| {
        let binding = history.last_binding(
            &crate::member_comms_id::roster_member_id_for_identity(identity.as_str()),
        )?;
        Some(MemberRuntimeBinding {
            agent_runtime_id: live_binding_runtime_id(binding)?,
            session_id: binding.session_id().cloned(),
        })
    });
    match binding {
        Some(binding) if minted => RestoreOutcome::Created { binding, draft },
        Some(binding) => RestoreOutcome::Resumed { binding, draft },
        None => RestoreOutcome::Dormant { draft },
    }
}

/// Each of `specs` refused alike by one refusal of the whole declaration: a
/// declaration Core answered no identity of, or one that could not be made.
fn refused_alike(
    specs: &[DurableAgentSpec],
    error: &IdentityRuntimeError,
) -> BTreeMap<AgentIdentity, Result<DeclaredIdentityAnswer, IdentityRuntimeError>> {
    specs
        .iter()
        .map(|spec| {
            (
                spec.identity.clone(),
                Err(shared_refusal(&spec.identity, error)),
            )
        })
        .collect()
}

/// `identity`'s copy of a refusal its whole declaration shares, kept typed
/// where it is a refusal of every identity alike.
fn shared_refusal(identity: &AgentIdentity, error: &IdentityRuntimeError) -> IdentityRuntimeError {
    match error {
        IdentityRuntimeError::FirstBootManifestUnreadable { path, detail } => {
            IdentityRuntimeError::FirstBootManifestUnreadable {
                path: path.clone(),
                detail: detail.clone(),
            }
        }
        IdentityRuntimeError::DeclarationNotApplied { retryable, detail } => {
            IdentityRuntimeError::DeclarationNotApplied {
                retryable: *retryable,
                detail: detail.clone(),
            }
        }
        IdentityRuntimeError::MemberHistoryUnavailable { detail } => {
            IdentityRuntimeError::IdentityHistoryUnavailable {
                identity: identity.clone(),
                detail: detail.clone(),
            }
        }
        other => IdentityRuntimeError::Internal(other.to_string()),
    }
}

/// The error of a declaration Core answered no identity of: retryable when
/// another apply of the mob was in progress.
fn declaration_not_applied(error: BridgeError) -> IdentityRuntimeError {
    IdentityRuntimeError::DeclarationNotApplied {
        retryable: matches!(error, BridgeError::DeclaredApplyPending { .. }),
        detail: error.to_string(),
    }
}

/// A candidate launch's refusal of a pending first-boot `Fresh` row of a
/// member Core keeps: the authoritative launch starts its fresh life,
/// replacing the member.
fn first_boot_fresh_pending(identity: &AgentIdentity) -> IdentityRuntimeError {
    IdentityRuntimeError::FirstBootRowPending {
        identity: identity.clone(),
        kind: FirstBootRowKind::Fresh,
        waiting_for: FirstBootWait::CarryOut,
        operation: CANDIDATE_FIRST_BOOT_FRESH,
    }
}

/// Every launch's hold of a role move this activation declared no migration
/// for: the identity's wakes are held on the session Core last ran it on
/// (`last`, Core's last binding of the identity); `None` when that binding
/// names no session.
fn role_migration_held(
    identity: &AgentIdentity,
    profile: &meerkat_mob::ProfileName,
    last: Option<&meerkat_mob::MemberBinding>,
) -> Option<IdentityRuntimeError> {
    let binding = last?;
    let session_id = binding.session_id()?.clone();
    Some(IdentityRuntimeError::WakeHeld {
        identity: identity.clone(),
        session_id,
        hold: WakeHold::RoleMigrationNotApplied,
        detail: format!(
            "the roster profile '{profile}' differs from the role '{}' Core last ran the \
             identity under, and this activation declared no migration from it",
            binding.role()
        ),
    })
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[path = "declare_tests.rs"]
mod tests;
