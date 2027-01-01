//! Rows for the seats a roster's declaration in Core's mob makes and the
//! first-boot carry-out, driven through the roster pass
//! ([`IdentityRuntime::declare_roster_pass`]), the doors (a delivery, a
//! materialization, a warm, which declare an identity alone first) and the
//! lifecycle verbs: every roster identity Core does not hold is seated
//! Dormant by one declaration of the roster, with nothing materialized; a
//! pending first-boot row is carried out by its identity's declaration; a
//! rotation a crash interrupted is Core's to finish; and the lifecycle
//! projection tells each seat and retirement once. The double answers
//! Core's declared apply through its own seat, rotation, revival and
//! restamp ([`apply_through_seats`]), and unlists as Core's seal does
//! ([`DeclaredSet`]).

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use meerkat_core::types::HandlingMode;
use tokio::sync::oneshot;

use super::*;
use crate::identity_first::bridge::{
    BridgeAdmissionError, BridgeDelivery, BridgeError, BridgeTurnReceipt, DormantSeatRequest,
    DormantSeatResult, MemberLifecycleJournalHead, MemberLifecycleJournalPage,
    MemberRuntimeBinding, MemberStanding, ResumeRejectionKind, ResumeSessionOutcome, SessionBridge,
};
use crate::identity_first::core_test_bridge::{
    CoreReadsBridge, DeclaredSet, apply_through_seats, bind_live, register_live, respawn_live,
    respawn_live_unretired, respawn_seat_live, rotate_live,
};
use crate::identity_first::core_test_members::CoreTestMembers;
use crate::identity_first::first_boot_manifest::FirstBootManifest;
use crate::identity_first::local_lease::LocalLeaseProvider;
use crate::identity_first::local_store::LocalContinuityStore;
use crate::identity_first::runtime::RetiredMemberObserver;
use crate::identity_first::{
    AgentAddressability, AgentBuildContext, AgentMemoryConfig, AgentMemoryRuntimeInjector,
    AgentRuntimeId, DurabilityPolicy, IdentityFirstRuntimeContext, IdentityRuntimeConfig,
    MutableRosterProvider, RetiredIdentityMember, RosterProvider, SessionSnapshot,
};
use crate::memory::distiller::{
    CompactionDiscardSource, DiscardEntry, DistillerClientHandle, DistillerConfig, DistillerEngine,
    DistillerError, DistillerProfile, TranscriptSlice, TranscriptSource,
};
use crate::memory::steward::{
    StewardClientHandle, StewardConfig, StewardEngine, StewardError, StewardProfile,
};

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::parse(name).expect("valid identity")
}

fn spec(identity: &AgentIdentity) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: identity.clone(),
        profile: meerkat_mob::ProfileName::from("personal"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: std::collections::BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

/// One seat call to Core: the identities and requested sessions it carried.
type SeatCall = Vec<(AgentIdentity, Option<SessionId>)>;

/// The compaction floor change a same-session successor's seat carries, as
/// the bridge's step takes it: none, a floor to set, or the floor's removal.
#[allow(
    clippy::option_option,
    reason = "the type of the bridge step's own parameter"
)]
type FloorChange = Option<Option<std::num::NonZeroU64>>;

/// One same-session successor Core was asked for: the identity, the seat's
/// build the host composed for it (none for a row's identity), and the
/// compaction floor change.
type SuccessorAsked = (AgentIdentity, Option<AgentBuildDraft>, FloorChange);

/// A hold on one read of Core's entry of a name: the reads counted here are
/// answered at once, the next one's answer is taken, and that read then
/// signals on the sender and waits for the receiver's release before it
/// hands the answer back.
type EntryGate = (usize, oneshot::Sender<()>, oneshot::Receiver<()>);

/// A Core that seats, rotates and releases members over a
/// [`CoreTestMembers`] history, and counts every other Core step a seat
/// must never take: a create, a resume, a wake. It keeps Core's residency
/// too, and counts each member build it makes: a revival, and a wake or a
/// delivery that finds its member not materialized.
///
/// It answers as Core does where a row depends on it: an identity's first
/// generation is zero; a seat of an identity Core holds is `AlreadySeated`
/// on the session it is bound to and refused on any other; a placed spec's
/// create is denied while its host is not bound.
#[derive(Default)]
struct SeatCore {
    core: CoreTestMembers,
    /// Core refuses this identity's seat, typed.
    refused: Option<AgentIdentity>,
    /// Core holds no durable copy of these sessions: a seat that names one
    /// is refused as Core refuses it (absent).
    unheld: Vec<SessionId>,
    /// Core's read of its entry of a name fails.
    entry_read_fails: bool,
    /// Core holds these identities as entries no member holds, each for
    /// this cause, until it seats a member of the identity.
    unseated: StdMutex<BTreeMap<AgentIdentity, meerkat_mob::UnseatedEntryCause>>,
    /// Holds one read of Core's entry of a name once Core answered it
    /// ([`EntryGate`]).
    entry_gate: StdMutex<Option<EntryGate>>,
    /// Core admits a delivery to a live member onto the member's session
    /// and records it; otherwise it delivers nothing.
    admits_deliveries: bool,
    /// Every delivery Core was asked for when it admits deliveries: the
    /// refused ones (a wake refused typed) included.
    delivery_attempts: AtomicUsize,
    /// Core ends the host preparation it keeps for an identity at that
    /// identity's declaration, first-boot request or not (its declared
    /// apply answers the identity it holds seated on that session).
    ends_host_preparation_at_declaration: bool,
    /// The state directory whose first-boot manifest each rotation reads, to
    /// record whether the manifest still listed the identity's row.
    manifest_dir: Option<std::path::PathBuf>,
    /// Each seat call, as the identities and requested sessions it carried.
    seat_calls: StdMutex<Vec<SeatCall>>,
    /// The session each fresh seat bound, by identity. Core derives a fresh
    /// seat's session from the identity and its generation, so a repeated
    /// fresh seat names the session the first one bound.
    fresh_seats: StdMutex<BTreeMap<AgentIdentity, SessionId>>,
    rotations: StdMutex<Vec<AgentIdentity>>,
    /// Each rotation, with whether the manifest in `manifest_dir` still
    /// listed the identity's first-boot row when Core was asked.
    rotations_listed: StdMutex<Vec<(AgentIdentity, bool)>>,
    releases: StdMutex<Vec<AgentIdentity>>,
    /// The member each admitted delivery went to.
    delivered: StdMutex<Vec<AgentRuntimeId>>,
    history_reads: AtomicUsize,
    creates: AtomicUsize,
    resumes: AtomicUsize,
    /// Every restamp of a declared role migration Core's declared apply made
    /// (`apply_declared_roster`): the successor seated Dormant, nothing built.
    restamps: AtomicUsize,
    wakes: AtomicUsize,
    /// Core keeps these sessions archived: a seat that names one, for an
    /// identity Core does not hold, answers `SessionArchived` and writes
    /// nothing.
    archived: Vec<SessionId>,
    /// Core's resume, and a declared role migration's restamp, bind the
    /// identity on the named session at its next generation instead of
    /// refusing it.
    resumes_onto_session: bool,
    /// The role migration this activation declares, by identity.
    migrations: BTreeMap<AgentIdentity, meerkat_mob::ProfileName>,
    /// The identities Core keeps host-pending: a delivery to one is refused
    /// until the declaration that carries its first-boot request out, a
    /// revival of its archived session, or its rotation, ends the mark.
    host_pending: StdMutex<BTreeSet<AgentIdentity>>,
    /// Core's member history read fails.
    history_read_fails: std::sync::atomic::AtomicBool,
    /// Core refuses each rotation before any of it starts.
    refuses_rotation: bool,
    /// Holds the next seat call inside Core: it signals that the call
    /// reached Core, then waits for the release.
    seat_gate: StdMutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Core refuses each wake with this verdict.
    wake_refusal: StdMutex<Option<meerkat_mob::MemberWakeRefusal>>,
    /// Core's build preparation retries: the identities whose build
    /// preparation their host asked to retry. Core refuses each one's wakes
    /// (a delivery's included) `BuildPreparationRetry` until the host
    /// retries the preparation
    /// ([`SessionBridge::resolve_member_build_preparation`]).
    build_preparation_retry: StdMutex<BTreeSet<AgentIdentity>>,
    /// The host's build preparer refuses these identities' builds,
    /// retryably: a wake Core makes of one records its retry and is refused
    /// for it.
    preparation_refuses: StdMutex<BTreeSet<AgentIdentity>>,
    /// Every build preparation retry the host asked Core for, by member id.
    resolves: StdMutex<Vec<String>>,
    /// Core answers each wake with this typed resume refusal on this
    /// session, as the bridge reads Core's Broken verdict on a member it
    /// holds.
    wake_rejection: StdMutex<Option<(ResumeRejectionKind, SessionId)>>,
    /// Core's session service keeps sessions in memory only: no session
    /// outlives its member. Otherwise the double cannot say.
    sessions_in_memory: bool,
    /// Core has the one-step same-session successor, and keeps each session
    /// beyond its member: each successor asked for is recorded and answered
    /// done. Otherwise the double answers that it has no such step.
    one_step_successor: bool,
    /// Core keeps each session beyond its member, whether or not it has
    /// the one-step successor.
    sessions_outlive_members: bool,
    /// Core refuses each same-session successor as one it cannot serve,
    /// before anything starts, with this detail.
    successor_unsupported_for_mode: Option<String>,
    /// What the runtime that hosts a member's session answers when asked
    /// whether it holds work for the session
    /// ([`SessionBridge::member_session_holds_work`]): `None`, the default,
    /// when it cannot say.
    holds_work: StdMutex<Option<bool>>,
    /// Answers to the next asks of that question, in order, before
    /// [`Self::holds_work`] answers the rest: what a member that takes up
    /// work between two asks looks like.
    holds_work_next: StdMutex<std::collections::VecDeque<Option<bool>>>,
    /// How often the runtime asked that question.
    holds_work_asked: AtomicUsize,
    /// Core answers the next same-session successor with this error. A
    /// typed refusal comes before the step started. Any other error comes
    /// after the retirement that seats the successor started and recorded
    /// its rotation: its start is journaled, and the member stays seated,
    /// retiring.
    successor_failure: StdMutex<Option<BridgeError>>,
    /// Core carries the next same-session successor out, seating it at the
    /// next generation on the member's session, and the bridge then answers
    /// it with this error: a step whose answer was lost after it committed.
    successor_seated_then_fails: StdMutex<Option<BridgeError>>,
    /// Scripted for the rebuild that does not keep its session: Core's seat
    /// of an identity it holds no member of binds a session of its own,
    /// whatever session the seat names.
    seats_on_another_session: bool,
    /// Each same-session successor Core was asked for.
    successors: StdMutex<Vec<SuccessorAsked>>,
    /// Core's rotation fails with this error after it started: Core
    /// journaled the start of the live incarnation's retirement, and ended
    /// neither the retirement nor the rotation.
    rotation_failure: StdMutex<Option<BridgeError>>,
    /// The bridge answers the next rotation with this error before it asks
    /// Core for anything (a spec it could not lower, say): nothing reaches
    /// Core.
    refuse_before_core: StdMutex<Option<BridgeError>>,
    /// Core carries the next rotation out, and the bridge then answers it
    /// with this error: a wrapper that ran Core's rotation and answered an
    /// error after it.
    answers_after_rotating: StdMutex<Option<BridgeError>>,
    /// Core compensates the next rotations' seats: the seat is journaled,
    /// then the spawn's membership step fails and Core closes the
    /// incarnation with a retirement that records no facts.
    compensate_next_rotations: AtomicUsize,
    /// Core starts the next retires and fails each before its end: its
    /// start is journaled, and the member stays seated, retiring.
    retire_starts_then_fails: AtomicUsize,
    /// The launch's member auth binding refuses these identities' member
    /// builds wherever Core builds one outside a wake, as the bridge reads
    /// the gateway's build check off Core's typed refusal: the live spawn
    /// of a fresh seat that owes a kickoff, and of the rotation of an
    /// identity Core does not hold that owes one (each refused before
    /// anything is seated), and a resume ([`SessionBridge::resume_session`]).
    /// A seat (an archived session's revival in Core's declared apply
    /// included), a declared role migration's restamp or a rotation that
    /// owes no kickoff builds nothing, so it is not refused here.
    route_refused: Vec<AgentIdentity>,
    /// Every rotation asked of Core, refused or carried out.
    rotation_calls: AtomicUsize,
    /// The sessions Core holds unborn: a seat named them and no wake has
    /// created them (`MemberBindingHistory::session_unborn`).
    unborn: StdMutex<BTreeSet<SessionId>>,
    /// The next reads of the head of Core's member lifecycle journal fail,
    /// as a store fault does.
    journal_head_failures: AtomicUsize,
    /// Core refuses the next rotations before any of them starts.
    refuse_next_rotations: AtomicUsize,
    /// Core refuses the next retires before any of them starts.
    refuse_next_retires: AtomicUsize,
    /// Holds the next retire inside Core once Core retired the member: it
    /// signals that, then waits for the release.
    retire_gate: StdMutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Every read of one identity's binding (`last_member_binding`). Core
    /// answers one by folding its whole member history, so each costs what
    /// a read of the history costs.
    binding_reads: AtomicUsize,
    /// The pages of Core's member lifecycle journal read after a cursor
    /// below this one fail, as a store fault does; zero fails none.
    journal_pages_fail_before: AtomicU64,
    /// Holds the next rotation inside Core before any of it starts: it
    /// signals that, then waits for the release.
    rotate_gate: StdMutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Holds the bridge's answer to the next rotation once Core carried the
    /// rotation out: it signals that, then waits for the release.
    rotated_gate: StdMutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// The incarnations Core holds materialized in this process, as Core's
    /// residency does: a revival (a resume) builds its member, a release or a
    /// retirement drops it, and a wake or a delivery that finds its seated
    /// member not materialized builds it.
    materialized: StdMutex<BTreeSet<AgentRuntimeId>>,
    /// Every member build Core made: each revival, and each wake or delivery
    /// that found its member not materialized.
    builds: AtomicUsize,
    /// The identities Core holds declared.
    declared: DeclaredSet,
    /// Every declared apply asked of Core (`apply_declared_roster`): one per
    /// declaration of a roster or of a door's one identity.
    apply_calls: AtomicUsize,
    /// Set while Core's seal of a complete roster retires the entries it no
    /// longer lists: each retirement starts for that cause.
    sealing: AtomicBool,
    /// Core's dispatch reports each admitted turn's own output, so a send
    /// or a dispatch the identity runtime tracks takes its ticketed lane.
    tracks_turn_output: bool,
    /// Every wake a governed input asked of Core before its bind.
    governed_wakes: AtomicUsize,
    /// The identities whose members Core holds for unpublished customizer
    /// tools (`ToolsNotPublished`).
    tools_held: StdMutex<BTreeSet<AgentIdentity>>,
    /// Every read of Core's whole list of the members it holds for
    /// unpublished customizer tools.
    tools_held_list_reads: AtomicUsize,
    /// Every read of whether Core holds one member for unpublished
    /// customizer tools.
    tools_held_point_reads: AtomicUsize,
    /// Core's reads of the members it holds for unpublished customizer
    /// tools fail, as a scope refusal or a store fault does.
    tools_held_reads_fail: AtomicBool,
}

/// Takes one from `counter` when it is above zero: whether it was.
fn take_one(counter: &AtomicUsize) -> bool {
    counter
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
            left.checked_sub(1)
        })
        .is_ok()
}

/// Whether a fresh life of `spec` owes a kickoff (an initial message, or an
/// autonomous host's first turn), which Core spawns live instead of seating
/// it Dormant.
fn owes_kickoff(spec: &DurableAgentSpec) -> bool {
    spec.initial_message.is_some()
        || matches!(
            spec.runtime_mode_override,
            Some(meerkat_mob::MobRuntimeMode::AutonomousHost)
        )
}

/// The bridge's answer for `identity`'s member build at `step` that the
/// launch's member auth binding refuses.
fn route_refusal(identity: &AgentIdentity, step: &str) -> BridgeError {
    BridgeError::MemberRouteRefused {
        kind: "member_auth_binding_uncarried",
        detail: format!(
            "{step} of {identity}: session error: member_auth_binding_uncarried: this member's \
             build enables web search where the provider's own search does not serve it"
        ),
    }
}

impl SeatCore {
    fn session_of(&self, identity: &AgentIdentity) -> Option<SessionId> {
        self.core
            .last_member_binding(identity)
            .expect("Core's history reads")
            .and_then(|binding| binding.session_id().cloned())
    }

    fn generation_of(&self, identity: &AgentIdentity) -> Option<u64> {
        self.core
            .last_member_binding(identity)
            .expect("Core's history reads")
            .map(|binding| binding.generation().get())
    }

    /// The generation Core seats `identity` at next: zero for an identity
    /// Core never held, then one past its last binding.
    fn next_generation(&self, identity: &AgentIdentity) -> Result<u64, BridgeError> {
        Ok(self
            .core
            .last_member_binding(identity)?
            .map_or(0, |binding| binding.generation().get() + 1))
    }

    /// Core materializes the incarnation `runtime_id` for a wake or a
    /// delivery: it builds the member when it is not materialized yet.
    fn materialize(&self, runtime_id: &AgentRuntimeId) {
        if lock(&self.materialized).insert(runtime_id.clone()) {
            self.builds.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The incarnation `runtime_id` is no longer materialized here: Core
    /// released or retired it.
    fn dematerialize(&self, runtime_id: &AgentRuntimeId) {
        lock(&self.materialized).remove(runtime_id);
    }

    /// Whether Core refuses a wake of `identity` for its build preparation
    /// retry: Core keeps one, or the host's preparer refuses the wake's
    /// preparation, which records one.
    fn refuses_for_build_preparation(&self, identity: &AgentIdentity) -> bool {
        let mut retries = lock(&self.build_preparation_retry);
        if retries.contains(identity) {
            return true;
        }
        if lock(&self.preparation_refuses).contains(identity) {
            retries.insert(identity.clone());
            return true;
        }
        false
    }

    /// Core's admission of one delivery to the member `runtime_id` names,
    /// on any lane: refused while the member's host preparation is pending,
    /// and (a member that is not materialized, which Core's dispatch wakes)
    /// for a build preparation retry Core keeps; otherwise the member is
    /// materialized and the delivery recorded on its session.
    fn admit_delivery(&self, runtime_id: &AgentRuntimeId) -> Result<SessionId, BridgeError> {
        if !self.admits_deliveries {
            return Err(BridgeError::Mob(format!(
                "{runtime_id}: a seat delivers nothing"
            )));
        }
        let pending = lock(&self.host_pending)
            .iter()
            .find(|identity| {
                self.core
                    .live_member(identity)
                    .ok()
                    .flatten()
                    .is_some_and(|live| &live.agent_runtime_id == runtime_id)
            })
            .cloned();
        self.delivery_attempts.fetch_add(1, Ordering::SeqCst);
        if let Some(identity) = pending {
            return Err(BridgeError::MemberWakeRefused {
                identity: member_id(&identity),
                refusal: meerkat_mob::MemberWakeRefusal::HostPreparationPending,
                detail: format!(
                    "{runtime_id}: Core refuses the wake while the host preparation is pending"
                ),
            });
        }
        // Core's dispatch wakes a member that is not materialized, and
        // refuses that wake for a build preparation retry it keeps.
        let woken = (!lock(&self.materialized).contains(runtime_id))
            .then(|| {
                let candidates: Vec<AgentIdentity> = {
                    let retries = lock(&self.build_preparation_retry);
                    let refuses = lock(&self.preparation_refuses);
                    retries.iter().chain(refuses.iter()).cloned().collect()
                };
                candidates.into_iter().find(|identity| {
                    self.core
                        .live_member(identity)
                        .ok()
                        .flatten()
                        .is_some_and(|live| &live.agent_runtime_id == runtime_id)
                })
            })
            .flatten();
        if let Some(identity) = woken
            && self.refuses_for_build_preparation(&identity)
        {
            return Err(BridgeError::MemberWakeRefused {
                identity: member_id(&identity),
                refusal: meerkat_mob::MemberWakeRefusal::BuildPreparationRetry,
                detail: "Core holds the member's wakes for the build preparation its host \
                         asked to retry"
                    .to_string(),
            });
        }
        let session = self
            .core
            .live_incarnation(runtime_id)
            .and_then(|(session, _)| session)
            .ok_or_else(|| BridgeError::Mob(format!("{runtime_id} is no live member")))?;
        // Core's dispatch materializes a member that is not live before it
        // delivers.
        self.materialize(runtime_id);
        lock(&self.delivered).push(runtime_id.clone());
        Ok(session)
    }
}

#[async_trait::async_trait]
impl SessionBridge for SeatCore {
    async fn create_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, BridgeError> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        // A placed spec's create reaches Core's spawn ladder, which denies a
        // host this mob has not bound before anything is built.
        if spec.placement.is_some() {
            return Err(BridgeError::Mob(format!(
                "spawn of {identity}: placement denied: {HOST_NOT_BOUND}"
            )));
        }
        Err(BridgeError::Mob(format!(
            "{identity}: a seat creates no member"
        )))
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
        session_id: &SessionId,
        _resume_from_role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        self.resumes.fetch_add(1, Ordering::SeqCst);
        if self.route_refused.contains(identity) {
            return Err(route_refusal(identity, "resume"));
        }
        // Core holds no durable copy of the session: Core refuses the resume
        // typed (absent), and binds nothing in its place.
        if self.unheld.contains(session_id) {
            return Err(BridgeError::ResumeRejected {
                kind: ResumeRejectionKind::Unavailable {
                    reason: meerkat_mob::error::SessionResumeUnavailableReason::Absent,
                },
                session_id: session_id.clone(),
                detail: "Core holds no durable copy of the session".to_string(),
            });
        }
        if !self.resumes_onto_session {
            return Err(BridgeError::Mob(format!(
                "{identity}: a seat resumes no session"
            )));
        }
        // Core's revival or restamp: the identity is bound on the session at
        // its next generation. A spawn ends no host preparation, and Core
        // refuses the plain retirement of an occupant while its host
        // preparation is pending: the retirement never reaches its terminal.
        let live = self.core.live_member(identity)?;
        if let Some(live) = live.as_ref() {
            if lock(&self.host_pending).contains(identity) {
                return Err(BridgeError::Mob(format!(
                    "{identity}: Core refuses retiring the occupant while its host preparation \
                     is pending"
                )));
            }
            self.dematerialize(&live.agent_runtime_id);
        }
        let generation = self.next_generation(identity)?;
        // The restamp of a live member on its own session is Core's rotation
        // onto the same session, whose retirement and seat name each other.
        // A resume of a live member onto another session retires the
        // occupant and then spawns, two rows that name no rotation; so is the
        // revival of one no member holds a spawn.
        let restamp = live
            .as_ref()
            .is_some_and(|live| live.session_id.as_ref() == Some(session_id));
        if !restamp && let Some(live) = live.as_ref() {
            self.core.retire(&live.agent_runtime_id);
        }
        let agent_runtime_id = if restamp {
            rotate_live(
                &self.core,
                identity,
                &spec.profile,
                generation,
                Some(session_id.clone()),
            )?
        } else {
            bind_live(
                &self.core,
                identity,
                &spec.profile,
                generation,
                Some(session_id.clone()),
            )?
        };
        // A resume is a spawn: Core builds the member, live.
        self.materialize(&agent_runtime_id);
        Ok(ResumeSessionOutcome::Resumed {
            session_id: session_id.clone(),
            agent_runtime_id,
        })
    }

    fn declared_role_migration(
        &self,
        identity: &AgentIdentity,
    ) -> Option<meerkat_mob::ProfileName> {
        self.migrations.get(identity).cloned()
    }

    async fn live_member(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<MemberRuntimeBinding>, BridgeError> {
        self.core.live_member(identity)
    }

    async fn live_member_scope(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberDeliveryScope>, BridgeError> {
        self.core.live_member_scope(identity)
    }

    async fn ensure_member_live(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<MemberRuntimeBinding>, BridgeError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        if let Some(refusal) = *lock(&self.wake_refusal) {
            return Err(BridgeError::MemberWakeRefused {
                identity: member_id(identity),
                refusal,
                detail: format!("Core refused the wake: {}", refusal.as_str()),
            });
        }
        // Core keeps the member's build preparation retry: the wake is
        // refused for it, and the host's preparer is not asked. Without one,
        // a preparer that refuses again makes Core record the retry. A
        // member Core holds materialized is not woken.
        let materialized = self
            .core
            .live_member(identity)?
            .is_some_and(|live| lock(&self.materialized).contains(&live.agent_runtime_id));
        if !materialized && self.refuses_for_build_preparation(identity) {
            return Err(BridgeError::MemberWakeRefused {
                identity: member_id(identity),
                refusal: meerkat_mob::MemberWakeRefusal::BuildPreparationRetry,
                detail: "Core holds the member's wakes for the build preparation its host \
                         asked to retry"
                    .to_string(),
            });
        }
        if let Some((kind, session_id)) = lock(&self.wake_rejection).clone() {
            return Err(BridgeError::ResumeRejected {
                kind,
                session_id,
                detail: "Core holds the member Broken".to_string(),
            });
        }
        let live = self.core.live_member(identity)?;
        if let Some(live) = live.as_ref() {
            self.materialize(&live.agent_runtime_id);
        }
        Ok(live)
    }

    async fn resolve_member_build_preparation(
        &self,
        member_id_asked: &meerkat_mob::AgentIdentity,
    ) -> Result<(), BridgeError> {
        lock(&self.resolves).push(member_id_asked.to_string());
        lock(&self.build_preparation_retry)
            .retain(|identity| member_id(identity) != *member_id_asked);
        Ok(())
    }

    async fn member_binding_history(
        &self,
    ) -> Result<meerkat_mob::MemberBindingHistory, BridgeError> {
        self.history_reads.fetch_add(1, Ordering::SeqCst);
        if self.history_read_fails.load(Ordering::SeqCst) {
            return Err(BridgeError::Mob(
                "Core's member history did not read".to_string(),
            ));
        }
        let unborn = lock(&self.unborn).iter().cloned().collect::<Vec<_>>();
        Ok(self.core.history()?.with_unborn_sessions(unborn))
    }

    async fn last_member_binding(
        &self,
        identity: &AgentIdentity,
    ) -> Result<Option<meerkat_mob::MemberBinding>, BridgeError> {
        self.binding_reads.fetch_add(1, Ordering::SeqCst);
        self.core.last_member_binding(identity)
    }

    async fn identity_management(
        &self,
        _identity: &AgentIdentity,
    ) -> Result<meerkat_mob::MemberIdentityManagement, BridgeError> {
        Ok(meerkat_mob::MemberIdentityManagement::CommandDriven)
    }

    async fn durable_identity_members(
        &self,
    ) -> Result<Vec<meerkat_mob::MemberBinding>, BridgeError> {
        self.core.durable_identity_members()
    }

    async fn identity_entry(
        &self,
        identity: &AgentIdentity,
    ) -> Result<crate::identity_first::CoreIdentityEntry, BridgeError> {
        if self.entry_read_fails {
            return Err(BridgeError::Mob(
                "Core's entry of the name did not read".to_string(),
            ));
        }
        let mut entry = self.core.identity_entry(identity, false);
        if entry.member.is_none()
            && let Some(cause) = lock(&self.unseated).get(identity).copied()
        {
            entry = crate::identity_first::CoreIdentityEntry::entry()
                .with_origin(meerkat_mob::IdentityEntryOrigin::Created)
                .with_unseated(cause);
        }
        let held = {
            let mut gate = lock(&self.entry_gate);
            match gate.as_mut() {
                Some((answered_first, ..)) if *answered_first > 0 => {
                    *answered_first -= 1;
                    None
                }
                Some(_) => gate.take(),
                None => None,
            }
        };
        if let Some((_, reached, release)) = held {
            let _ = reached.send(());
            let _ = release.await;
        }
        Ok(entry)
    }

    async fn seat_dormant_members(
        &self,
        requests: Vec<DormantSeatRequest>,
    ) -> Result<Vec<(AgentIdentity, DormantSeatResult)>, BridgeError> {
        let gate = lock(&self.seat_gate).take();
        if let Some((reached, release)) = gate {
            let _ = reached.send(());
            let _ = release.await;
        }
        let mut call = Vec::with_capacity(requests.len());
        let mut results = Vec::with_capacity(requests.len());
        for request in requests {
            call.push((request.identity.clone(), request.session.clone()));
            // Core spawns a fresh seat that owes a kickoff live, and the
            // gateway's build check refuses that spawn.
            if self.route_refused.contains(&request.identity)
                && request.session.is_none()
                && owes_kickoff(&request.spec)
            {
                results.push((
                    request.identity.clone(),
                    DormantSeatResult::Refused(route_refusal(&request.identity, "seat")),
                ));
                continue;
            }
            if self.refused.as_ref() == Some(&request.identity) {
                results.push((
                    request.identity.clone(),
                    DormantSeatResult::Refused(BridgeError::Mob(format!(
                        "Core refused the seat of {}",
                        request.identity
                    ))),
                ));
                continue;
            }
            if let Some(session_id) = request
                .session
                .as_ref()
                .filter(|session| self.unheld.contains(session))
            {
                results.push((
                    request.identity.clone(),
                    DormantSeatResult::Refused(BridgeError::ResumeRejected {
                        kind: ResumeRejectionKind::Unavailable {
                            reason: meerkat_mob::error::SessionResumeUnavailableReason::Absent,
                        },
                        session_id: session_id.clone(),
                        detail: format!("Core holds no durable copy of session {session_id}"),
                    }),
                ));
                continue;
            }
            if let Some(session_id) = request
                .session
                .as_ref()
                .filter(|session| self.archived.contains(session))
                && self.core.live_member(&request.identity)?.is_none()
            {
                results.push((
                    request.identity.clone(),
                    DormantSeatResult::SessionArchived {
                        session_id: session_id.clone(),
                    },
                ));
                continue;
            }
            if let Some(live) = self.core.live_member(&request.identity)? {
                // Core holds the identity seated: a seat of the session it
                // is bound to is `AlreadySeated`, and any other seat is
                // refused (Core's `MemberAlreadyExists`), its binding left
                // as it is.
                let seated_on = match &request.session {
                    Some(session) => Some(session.clone()),
                    None => lock(&self.fresh_seats).get(&request.identity).cloned(),
                };
                let result = match (live.session_id, seated_on) {
                    (Some(bound), Some(seated_on)) if bound == seated_on => {
                        lock(&self.host_pending).remove(&request.identity);
                        DormantSeatResult::AlreadySeated { session_id: bound }
                    }
                    _ => DormantSeatResult::Refused(BridgeError::Mob(format!(
                        "member '{}' already exists: Core holds it seated on another session",
                        request.identity
                    ))),
                };
                results.push((request.identity.clone(), result));
                continue;
            }
            // Scripted: the seat binds a session of its own, not the one it
            // names.
            let session_id = match &request.session {
                Some(session) if !self.seats_on_another_session => session.clone(),
                _ => SessionId::new(),
            };
            if request.session.is_none() || self.seats_on_another_session {
                lock(&self.fresh_seats).insert(request.identity.clone(), session_id.clone());
            }
            let generation = self.next_generation(&request.identity)?;
            bind_live(
                &self.core,
                &request.identity,
                &request.spec.profile,
                generation,
                Some(session_id.clone()),
            )?;
            lock(&self.host_pending).remove(&request.identity);
            results.push((
                request.identity.clone(),
                DormantSeatResult::Seated { session_id },
            ));
        }
        lock(&self.seat_calls).push(call);
        Ok(results)
    }

    async fn rotate_member(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        _draft: &AgentBuildDraft,
    ) -> Result<SessionId, BridgeError> {
        self.rotation_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(refusal) = lock(&self.refuse_before_core).take() {
            return Err(refusal);
        }
        let gate = lock(&self.rotate_gate).take();
        if let Some((reached, release)) = gate {
            let _ = reached.send(());
            let _ = release.await;
        }
        // The rotation of an identity Core does not hold that owes a
        // kickoff is Core's live spawn of its fresh life, which the
        // gateway's build check refuses.
        if self.route_refused.contains(identity)
            && self.core.live_member(identity)?.is_none()
            && owes_kickoff(spec)
        {
            return Err(route_refusal(identity, "rotate_member"));
        }
        if self.refuses_rotation {
            return Err(BridgeError::RotationRefused {
                identity: crate::member_comms_id::roster_member_id_for_identity(identity.as_str()),
                detail: "the mob is not running".to_string(),
            });
        }
        if take_one(&self.refuse_next_rotations) {
            return Err(BridgeError::RotationRefused {
                identity: crate::member_comms_id::roster_member_id_for_identity(identity.as_str()),
                detail: "the member's other lifecycle operation has not ended".to_string(),
            });
        }
        if let Some(failure) = lock(&self.rotation_failure).take() {
            if let Some(live) = self.core.live_member(identity)? {
                self.core.start_retirement(
                    &live.agent_runtime_id,
                    Some(meerkat_mob::RotationTarget::FreshSession),
                );
            }
            return Err(failure);
        }
        let listed = self.manifest_dir.as_deref().is_some_and(|dir| {
            FirstBootManifest::read(dir)
                .ok()
                .flatten()
                .is_some_and(|manifest| {
                    manifest.rows().iter().any(|row| row.identity() == identity)
                })
        });
        lock(&self.rotations).push(identity.clone());
        lock(&self.rotations_listed).push((identity.clone(), listed));
        if let Some(live) = self.core.live_member(identity)? {
            self.dematerialize(&live.agent_runtime_id);
        }
        let generation = self.next_generation(identity)?;
        let session_id = SessionId::new();
        // One step retires the live incarnation and seats the next one, and
        // its journal rows name each other, as Core's rotation's do.
        rotate_live(
            &self.core,
            identity,
            &spec.profile,
            generation,
            Some(session_id.clone()),
        )?;
        lock(&self.host_pending).remove(identity);
        if take_one(&self.compensate_next_rotations) {
            self.core.compensate(identity);
            return Err(BridgeError::Mob(format!(
                "{identity}: the fresh life's membership step failed, and Core compensated its \
                 spawn"
            )));
        }
        if let Some(error) = lock(&self.answers_after_rotating).take() {
            return Err(error);
        }
        let gate = lock(&self.rotated_gate).take();
        if let Some((rotated, release)) = gate {
            let _ = rotated.send(());
            let _ = release.await;
        }
        Ok(session_id)
    }

    async fn release_member(&self, identity: &AgentIdentity) -> Result<(), BridgeError> {
        lock(&self.releases).push(identity.clone());
        // The member stays seated at its generation, not materialized.
        if let Some(live) = self.core.live_member(identity)? {
            self.dematerialize(&live.agent_runtime_id);
        }
        Ok(())
    }

    async fn session_outlives_member(&self, _session_id: &SessionId) -> Result<bool, BridgeError> {
        if self.sessions_in_memory {
            return Ok(false);
        }
        if self.one_step_successor || self.sessions_outlive_members {
            return Ok(true);
        }
        Err(BridgeError::Unsupported {
            operation: "session_outlives_member",
        })
    }

    async fn member_session_holds_work(&self, _session_id: &SessionId) -> Option<bool> {
        self.holds_work_asked.fetch_add(1, Ordering::SeqCst);
        let scripted = lock(&self.holds_work_next).pop_front();
        match scripted {
            Some(answer) => answer,
            None => *lock(&self.holds_work),
        }
    }

    async fn deliver_admitted(
        &self,
        runtime_id: &AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<SessionId, BridgeError> {
        self.admit_delivery(runtime_id)
    }

    fn tracks_turn_output(&self) -> bool {
        self.tracks_turn_output
    }

    async fn begin_delivery_with_output(
        &self,
        runtime_id: &AgentRuntimeId,
        _delivery: BridgeDelivery,
    ) -> Result<BridgeTurnReceipt, BridgeAdmissionError> {
        let session = self.admit_delivery(runtime_id)?;
        Ok(BridgeTurnReceipt::with_output(
            Ok::<_, BridgeError>(session),
            async { Ok::<_, BridgeError>(crate::identity_first::types::TurnOutput::NoOwnResult) },
        ))
    }

    async fn begin_awaiting_commit(
        &self,
        runtime_id: &AgentRuntimeId,
        _content: &meerkat_core::ContentInput,
        _system_prompt: Option<&str>,
        _injected_context: &[meerkat_core::ContentInput],
        _handling_mode: HandlingMode,
        _interaction_id: Option<&str>,
    ) -> Result<BridgeTurnReceipt, BridgeAdmissionError> {
        let session = self.admit_delivery(runtime_id)?;
        Ok(BridgeTurnReceipt::new(
            Ok::<_, BridgeError>(session),
            async { Ok::<(), BridgeError>(()) },
        ))
    }

    async fn wake_for_governed_input(
        &self,
        identity: &AgentIdentity,
    ) -> Result<(), BridgeAdmissionError> {
        self.governed_wakes.fetch_add(1, Ordering::SeqCst);
        if lock(&self.host_pending).contains(identity) {
            return Err(BridgeAdmissionError::MemberWakeRefused {
                identity: member_id(identity),
                refusal: meerkat_mob::MemberWakeRefusal::HostPreparationPending,
                detail: format!(
                    "{identity}: Core refuses the wake while the host preparation is pending"
                ),
            });
        }
        let materialized = self
            .core
            .live_member(identity)?
            .is_some_and(|live| lock(&self.materialized).contains(&live.agent_runtime_id));
        if !materialized && self.refuses_for_build_preparation(identity) {
            return Err(BridgeAdmissionError::MemberWakeRefused {
                identity: member_id(identity),
                refusal: meerkat_mob::MemberWakeRefusal::BuildPreparationRetry,
                detail: "Core holds the member's wakes for the build preparation its host \
                         asked to retry"
                    .to_string(),
            });
        }
        Ok(())
    }

    fn members_holding_run_starts_for_published_tools(
        &self,
    ) -> Result<Vec<meerkat_mob::AgentIdentity>, BridgeError> {
        self.tools_held_list_reads.fetch_add(1, Ordering::SeqCst);
        if self.tools_held_reads_fail.load(Ordering::SeqCst) {
            return Err(BridgeError::Mob(
                "Core's members held for unpublished customizer tools did not read".to_string(),
            ));
        }
        Ok(lock(&self.tools_held).iter().map(member_id).collect())
    }

    fn member_holds_run_starts_for_published_tools(
        &self,
        member: &meerkat_mob::AgentIdentity,
    ) -> Result<bool, BridgeError> {
        self.tools_held_point_reads.fetch_add(1, Ordering::SeqCst);
        if self.tools_held_reads_fail.load(Ordering::SeqCst) {
            return Err(BridgeError::Mob(
                "Core's hold of the member for unpublished customizer tools did not read"
                    .to_string(),
            ));
        }
        Ok(lock(&self.tools_held)
            .iter()
            .any(|identity| member_id(identity) == *member))
    }

    async fn checkpoint_session(
        &self,
        runtime_id: &AgentRuntimeId,
        _session_id: &SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        Err(BridgeError::Mob(format!(
            "{runtime_id}: a seat checkpoints nothing"
        )))
    }

    async fn respawn_member_on_own_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        composed: Option<&AgentBuildDraft>,
        compaction_floor: Option<Option<std::num::NonZeroU64>>,
    ) -> Result<(), BridgeError> {
        if let Some(detail) = &self.successor_unsupported_for_mode {
            return Err(BridgeError::UnsupportedForMode {
                identity: crate::member_comms_id::roster_member_id_for_identity(identity.as_str()),
                mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                detail: detail.clone(),
            });
        }
        if !self.one_step_successor {
            return Err(BridgeError::Unsupported {
                operation: "respawn_member_on_own_session",
            });
        }
        if let Some(error) = lock(&self.successor_seated_then_fails).take() {
            // Core carried the step out: the successor holds the identity
            // on the member's session at the next generation.
            let live = self.core.live_member(identity)?.ok_or_else(|| {
                BridgeError::Mob(format!("{identity}: Core holds no member to respawn"))
            })?;
            let generation = self.next_generation(identity)?;
            rotate_live(
                &self.core,
                identity,
                &spec.profile,
                generation,
                live.session_id,
            )?;
            lock(&self.successors).push((identity.clone(), composed.cloned(), compaction_floor));
            return Err(error);
        }
        if let Some(error) = lock(&self.successor_failure).take() {
            // Only a typed refusal comes before the step started: any other
            // error comes after Core journaled the start of the retirement
            // that seats the successor.
            if !matches!(error, BridgeError::RotationRefused { .. })
                && let Some(live) = self.core.live_member(identity)?
            {
                self.core.start_retirement(&live.agent_runtime_id, None);
            }
            return Err(error);
        }
        lock(&self.successors).push((identity.clone(), composed.cloned(), compaction_floor));
        Ok(())
    }

    async fn retire_member(&self, runtime_id: &AgentRuntimeId) -> Result<(), BridgeError> {
        if take_one(&self.refuse_next_retires) {
            return Err(BridgeError::Mob(format!(
                "{runtime_id}: Core refused the retire before any of it started"
            )));
        }
        // Core's seal starts the retirement of an entry the complete roster
        // no longer lists for that cause.
        if self.sealing.load(Ordering::SeqCst) {
            self.core.start_unlisting(runtime_id);
        }
        if take_one(&self.retire_starts_then_fails) {
            self.core.start_retirement(runtime_id, None);
            return Err(BridgeError::Mob(format!(
                "{runtime_id}: Core started the retirement and failed before its end"
            )));
        }
        self.core.retire(runtime_id);
        self.dematerialize(runtime_id);
        let gate = lock(&self.retire_gate).take();
        if let Some((reached, release)) = gate {
            let _ = reached.send(());
            let _ = release.await;
        }
        Ok(())
    }

    async fn member_lifecycle_journal_head(
        &self,
    ) -> Result<MemberLifecycleJournalHead, BridgeError> {
        if take_one(&self.journal_head_failures) {
            return Err(BridgeError::Mob(
                "the head of Core's member lifecycle journal did not read".to_string(),
            ));
        }
        self.core.journal_head()
    }

    fn mob_incarnation(&self) -> Option<String> {
        Some(crate::identity_first::core_test_members::JOURNAL_INCARNATION.to_string())
    }

    async fn member_standing(
        &self,
        identity: &AgentIdentity,
    ) -> Result<MemberStanding, BridgeError> {
        self.core.member_standing(identity)
    }

    async fn member_lifecycle_journal_page(
        &self,
        after: u64,
        limit: usize,
    ) -> Result<MemberLifecycleJournalPage, BridgeError> {
        if after < self.journal_pages_fail_before.load(Ordering::SeqCst) {
            return Err(BridgeError::Mob(format!(
                "Core's member lifecycle journal after {after} did not read"
            )));
        }
        self.core.journal_page(after, limit)
    }

    /// Core's declared apply through this double's own seat, rotation and
    /// role restamp ([`apply_through_seats`]). Core's declaration step
    /// carries out the first-boot `Resume` request of an identity it holds
    /// seated, ending its host preparation before the identity's verdict is
    /// realized (a role restamp's retirement of the occupant included). Core
    /// revives an archived session as a Dormant seat at the identity's next
    /// generation, which ends its host preparation and builds nothing, and
    /// unlists as its seal does ([`DeclaredSet`]), each retirement it starts
    /// journaled for that cause.
    async fn apply_declared_roster(
        &self,
        roster: crate::identity_first::DeclaredRosterRequest,
    ) -> Result<crate::identity_first::DeclaredRosterAnswer, crate::identity_first::BridgeError>
    {
        self.apply_calls.fetch_add(1, Ordering::SeqCst);
        if self.ends_host_preparation_at_declaration {
            for declared in &roster.identities {
                lock(&self.host_pending).remove(&declared.spec.identity);
            }
        }
        let mut carried_out = BTreeSet::new();
        for (identity, request) in &roster.first_boot_requests {
            if matches!(request, meerkat_mob::FirstBootRequest::Resume { .. })
                && self.core.live_member(identity)?.is_some()
            {
                lock(&self.host_pending).remove(identity);
                carried_out.insert(identity.clone());
            }
        }
        let revive = |identity: &AgentIdentity, spec: &DurableAgentSpec, session: &SessionId| {
            let generation = self.next_generation(identity)?;
            bind_live(
                &self.core,
                identity,
                &spec.profile,
                generation,
                Some(session.clone()),
            )?;
            lock(&self.host_pending).remove(identity);
            Ok(())
        };
        // A declared role migration, once the member was released: Core's
        // rotation onto its own session under the new role, the successor
        // seated Dormant with nothing built (the next wake builds it). Core
        // refuses the occupant's retirement while its host preparation is
        // pending.
        let restamp = |identity: &AgentIdentity, spec: &DurableAgentSpec, session: &SessionId| {
            self.restamps.fetch_add(1, Ordering::SeqCst);
            if !self.resumes_onto_session {
                return Err(BridgeError::Mob(format!(
                    "{identity}: a seat restamps no member"
                )));
            }
            if lock(&self.host_pending).contains(identity) {
                return Err(BridgeError::Mob(format!(
                    "{identity}: Core refuses retiring the occupant while its host preparation \
                     is pending"
                )));
            }
            let generation = self.next_generation(identity)?;
            rotate_live(
                &self.core,
                identity,
                &spec.profile,
                generation,
                Some(session.clone()),
            )?;
            Ok(generation)
        };
        let mut answer = apply_through_seats(self, &roster, Some(&revive), Some(&restamp)).await?;
        answer.first_boot_requests_carried_out.extend(carried_out);
        // Core ends an identity's host preparation in the step that carries
        // its first-boot request out.
        for identity in &answer.first_boot_requests_carried_out {
            lock(&self.host_pending).remove(identity);
        }
        self.sealing.store(true, Ordering::SeqCst);
        let unlisted = self.declared.apply(self, &roster).await;
        self.sealing.store(false, Ordering::SeqCst);
        answer.unlisted = unlisted?;
        Ok(answer)
    }
}

/// The roster pass's declaration of `specs`, a partial roster, as a
/// bootstrap or a refresh makes it ([`IdentityRuntime::declare_roster_pass`]):
/// each listed identity is registered whatever Core answers, and one hosted
/// on its first use is left for it. Each identity's restore outcome.
async fn roster_pass(
    runtime: &IdentityRuntime,
    specs: &[DurableAgentSpec],
    customizer: Option<&dyn AgentCustomizer>,
) -> BTreeMap<AgentIdentity, crate::identity_first::orchestrator::RestoreOutcome> {
    runtime
        .declare_roster_pass(
            specs,
            false,
            true,
            customizer,
            HostedIdentities::LeaveForFirstUse,
        )
        .await
        .outcomes
}

/// The typed refusal a roster pass answered for an identity, if it refused.
fn pass_refusal(
    outcome: &crate::identity_first::orchestrator::RestoreOutcome,
) -> Option<&IdentityRuntimeError> {
    match outcome {
        crate::identity_first::orchestrator::RestoreOutcome::Refused(error) => Some(error.as_ref()),
        _ => None,
    }
}

/// The member binding a roster pass answered for an identity: `Created` on
/// a session the declaration started, `Resumed` on one Core held, with
/// whether it was created. `None` for a dormant or refused outcome.
fn pass_binding(
    outcome: &crate::identity_first::orchestrator::RestoreOutcome,
) -> Option<(bool, &MemberRuntimeBinding)> {
    match outcome {
        crate::identity_first::orchestrator::RestoreOutcome::Created { binding, .. } => {
            Some((true, binding))
        }
        crate::identity_first::orchestrator::RestoreOutcome::Resumed { binding, .. } => {
            Some((false, binding))
        }
        _ => None,
    }
}

/// A runtime whose Core is `core`, over the first-boot manifest in
/// `state_dir` when there is one.
fn runtime_over(state_dir: Option<&std::path::Path>, core: &Arc<SeatCore>) -> Arc<IdentityRuntime> {
    let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory().expect("store")),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "seat-rows".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(core.clone()),
        default_timeout: None,
    }));
    runtime.set_first_boot_state_dir(state_dir.map(std::path::Path::to_path_buf));
    runtime
}

async fn register_all(runtime: &IdentityRuntime, specs: &[DurableAgentSpec]) {
    for spec in specs {
        runtime
            .register(spec.clone())
            .await
            .expect("the identity registers");
    }
}

/// How Core denies the create of a member placed on a host this mob has not
/// bound.
const HOST_NOT_BOUND: &str = "host is not bound in this mob";

/// `count` first-boot `Resume` rows, each on a session of its own, in
/// identity order.
fn resume_rows(count: usize) -> Vec<FirstBootRow> {
    (0..count)
        .map(|index| FirstBootRow::Resume {
            identity: identity(&format!("personal:row-{index:02}")),
            session: SessionId::new(),
        })
        .collect()
}

/// The specs of `rows`' identities, in order.
fn row_specs(rows: &[FirstBootRow]) -> Vec<DurableAgentSpec> {
    rows.iter().map(|row| spec(row.identity())).collect()
}

/// The rows the manifest in `state_dir` lists, `None` once it is gone.
fn manifest_rows(state_dir: &std::path::Path) -> Option<Vec<FirstBootRow>> {
    FirstBootManifest::read(state_dir)
        .expect("the manifest reads")
        .map(FirstBootManifest::into_rows)
}

/// The identities whose rows the bootstrap status lists as pending.
fn pending(runtime: &IdentityRuntime) -> Vec<AgentIdentity> {
    runtime
        .identity_bootstrap_status()
        .first_boot_pending
        .into_iter()
        .map(|row| row.identity)
        .collect()
}

/// A hook that holds a declaration right before its manifest rewrite: it
/// says when the declaration got there, then waits for `released` (forever,
/// when that never resolves).
fn hold_at_rewrite(
    runtime: &IdentityRuntime,
    released: impl std::future::Future<Output = ()> + Send + 'static,
) -> oneshot::Receiver<()> {
    let (at_rewrite, reached_rewrite) = oneshot::channel::<()>();
    runtime.set_first_boot_batch_hook(Box::new(move || {
        Box::pin(async move {
            let _ = at_rewrite.send(());
            released.await;
        })
    }));
    reached_rewrite
}

/// A roster pass declares its roster together, never an identity at a time:
/// one declared apply of the whole roster's facts, and, since Core's
/// verdict seats each identity, one more of the whole roster with the builds
/// Core asked for. Core seats every identity it does not hold Dormant, in
/// one step, and the pass reads Core's member history a fixed number of
/// times, two at most, however many identities the roster lists: no read
/// per identity. Nothing is created, resumed or woken: each identity is a
/// member bound to a fresh session Core minted, and a delivery materializes
/// it.
#[tokio::test]
async fn x3_r15_a_compile_seats_every_unheld_identity_in_one_core_call_and_wakes_none() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let specs = ["personal:alice", "personal:bob", "personal:carol"]
        .map(|name| spec(&identity(name)))
        .to_vec();

    let outcomes = roster_pass(&runtime, &specs, None).await;

    for spec in &specs {
        let (created, binding) = pass_binding(&outcomes[&spec.identity]).unwrap_or_else(|| {
            panic!(
                "{} is seated: {:?}",
                spec.identity, outcomes[&spec.identity]
            )
        });
        assert!(created, "{}: a fresh seat", spec.identity);
        assert_eq!(binding.session_id, core.session_of(&spec.identity));
    }
    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst),
        2,
        "the whole roster's facts, then the whole roster with its builds"
    );
    let calls = lock(&core.seat_calls).clone();
    assert_eq!(calls.len(), 1, "Core seats the whole roster in one step");
    assert_eq!(
        calls[0],
        specs
            .iter()
            .map(|spec| (spec.identity.clone(), None))
            .collect::<Vec<_>>()
    );
    let history_reads = core.history_reads.load(Ordering::SeqCst);
    assert!(
        history_reads <= 2,
        "two reads of Core's member history at most for the whole pass of three \
         identities: {history_reads}"
    );
    assert_eq!(core.creates.load(Ordering::SeqCst), 0);
    assert_eq!(core.resumes.load(Ordering::SeqCst), 0);
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0, "a seat wakes nothing");
}

/// A mixed pass keeps its old member and builds only the two new seats.
/// With neither an explicit nor an installed customizer, building the
/// drafts must not wait for a copy of the managed topology.
#[tokio::test]
async fn roster_builds_without_a_customizer_need_no_topology_snapshot() {
    use crate::identity_first::orchestrator::RestoreOutcome;

    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let specs = ["personal:zed", "personal:bob", "personal:alice"].map(|name| {
        let mut row = spec(&identity(name));
        row.additional_instructions.push(name.to_string());
        row
    });
    roster_pass(&runtime, &specs[1..2], None).await;
    let previous = core.session_of(&specs[1].identity);
    let topology = runtime.desired_peer_edges.write().await;
    let outcomes =
        tokio::time::timeout(Duration::from_secs(2), roster_pass(&runtime, &specs, None))
            .await
            .expect("plain drafts do not read the topology");
    drop(topology);

    assert_eq!(outcomes.len(), specs.len());
    for (index, row) in specs.iter().enumerate() {
        let draft = match &outcomes[&row.identity] {
            RestoreOutcome::Created { draft, .. } if index != 1 => draft,
            RestoreOutcome::Resumed { draft, binding } if index == 1 => {
                assert_eq!(binding.session_id, previous);
                draft
            }
            other => panic!("unexpected result for {}: {other:?}", row.identity),
        };
        assert_eq!(draft, &IdentityRuntime::base_build_draft(row));
    }
    assert_eq!(
        lock(&core.seat_calls).last().unwrap(),
        &vec![
            (specs[0].identity.clone(), None),
            (specs[2].identity.clone(), None)
        ]
    );

    // An installed customizer must still run when the caller supplies none.
    runtime
        .set_agent_customizer(Some(Arc::new(RefusesBuilds::default())))
        .await;
    let extra = identity("personal:extra");
    let refused = roster_pass(&runtime, &[spec(&extra)], None).await;
    assert!(pass_refusal(&refused[&extra]).is_some());
    assert!(core.session_of(&extra).is_none());
}

/// A roster pass over identities Core already holds seats nothing again:
/// Core keeps every member, nothing is seated, rotated or woken, and the
/// pass reads Core's member history two times at most, as a pass that
/// seats does: no read per identity. The roster lists three identities, one
/// more than the bound, so a pass that read once per identity would read
/// three times.
#[tokio::test]
async fn r15_a_compile_over_seated_identities_seats_nothing_again() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let specs = ["personal:alice", "personal:bob", "personal:carol"]
        .map(|name| spec(&identity(name)))
        .to_vec();
    roster_pass(&runtime, &specs, None).await;
    let history_reads = core.history_reads.load(Ordering::SeqCst);

    let outcomes = roster_pass(&runtime, &specs, None).await;

    assert!(
        outcomes
            .values()
            .all(|outcome| pass_binding(outcome).is_some_and(|(created, _)| !created)),
        "Core keeps every member: {outcomes:?}"
    );
    assert_eq!(lock(&core.seat_calls).len(), 1, "no second seat");
    assert!(lock(&core.rotations).is_empty(), "nothing is rotated");
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0, "nothing is woken");
    let pass_reads = core.history_reads.load(Ordering::SeqCst) - history_reads;
    assert!(
        pass_reads <= 2,
        "two reads of Core's member history at most for the pass of three identities: \
         {pass_reads}"
    );
}

/// The first-boot carry-out: each pending `Resume` row is its identity's
/// seat on the row's session, all of them in the roster's one declaration,
/// and the manifest is rewritten once for the whole pass (here removed, every
/// row being done). Nothing is resumed or woken.
#[tokio::test]
async fn first_boot_resume_rows_are_seats_on_their_sessions_and_the_manifest_is_rewritten_once() {
    let rows = (0..6)
        .map(|index| FirstBootRow::Resume {
            identity: identity(&format!("personal:row-{index:02}")),
            session: SessionId::new(),
        })
        .collect::<Vec<_>>();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = rows
        .iter()
        .map(|row| spec(row.identity()))
        .collect::<Vec<_>>();

    let outcomes = roster_pass(&runtime, &specs, None).await;

    for row in &rows {
        assert!(
            pass_refusal(&outcomes[row.identity()]).is_none(),
            "{}: {:?}",
            row.identity(),
            outcomes[row.identity()]
        );
        assert_eq!(
            core.session_of(row.identity()).as_ref(),
            Some(row.session()),
            "{} is seated on its row's session",
            row.identity()
        );
    }
    assert_eq!(lock(&core.seat_calls).len(), 1);
    assert_eq!(core.resumes.load(Ordering::SeqCst), 0);
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0);
    assert_eq!(
        FirstBootManifest::read(state_dir.path()).expect("reads"),
        None,
        "every row is done"
    );
    assert_eq!(runtime.first_boot_rewrites.load(Ordering::SeqCst), 1);
    assert!(
        runtime
            .identity_bootstrap_status()
            .first_boot_pending
            .is_empty()
    );
}

/// A row whose seat Core refuses fails alone: its identity's outcome is the
/// typed refusal, its row is the only one the one rewritten manifest still
/// holds and the status still lists, and every other row is carried out.
#[tokio::test]
async fn a_refused_first_boot_seat_fails_alone_and_stays_in_the_rewritten_manifest() {
    let rows = (0..4)
        .map(|index| FirstBootRow::Resume {
            identity: identity(&format!("personal:row-{index:02}")),
            session: SessionId::new(),
        })
        .collect::<Vec<_>>();
    let refused = rows[2].identity().clone();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore {
        refused: Some(refused.clone()),
        ..SeatCore::default()
    });
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = rows
        .iter()
        .map(|row| spec(row.identity()))
        .collect::<Vec<_>>();

    let outcomes = roster_pass(&runtime, &specs, None).await;

    assert!(
        pass_refusal(&outcomes[&refused]).is_some(),
        "the refused row fails: {:?}",
        outcomes[&refused]
    );
    assert_eq!(
        core.session_of(&refused),
        None,
        "the refused row binds nothing"
    );
    for row in rows.iter().filter(|row| row.identity() != &refused) {
        assert!(
            pass_refusal(&outcomes[row.identity()]).is_none(),
            "{}",
            row.identity()
        );
        assert_eq!(
            core.session_of(row.identity()).as_ref(),
            Some(row.session())
        );
    }
    let left = FirstBootManifest::read(state_dir.path())
        .expect("reads")
        .expect("the refused row keeps the manifest")
        .into_rows();
    assert_eq!(
        left.iter().map(FirstBootRow::identity).collect::<Vec<_>>(),
        vec![&refused]
    );
    assert_eq!(runtime.first_boot_rewrites.load(Ordering::SeqCst), 1);
    assert_eq!(
        runtime
            .identity_bootstrap_status()
            .first_boot_pending
            .into_iter()
            .map(|row| row.identity)
            .collect::<Vec<_>>(),
        vec![refused]
    );
}

/// A host customizer that refuses every build until it is let build.
#[derive(Default)]
struct RefusesBuilds(std::sync::atomic::AtomicBool);

#[async_trait::async_trait]
impl AgentCustomizer for RefusesBuilds {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if self.0.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(crate::identity_first::CustomizerError::BuildFailed(
                "the host refuses the build".to_string(),
            ))
        }
    }

    async fn after_create(
        &self,
        _identity: &AgentIdentity,
        _session_id: &SessionId,
        _context: &crate::mob_handle_runtime::SessionCreatedContext,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        Ok(())
    }
}

/// A first-boot row leaves the manifest only when Core names its request
/// carried out. Core answers the first round of a compile `BuildRequired` for
/// the row's identity, keeping the request and carrying nothing out; when the
/// host's customizer then refuses the build, the identity fails, nothing is
/// seated, and the row stays. The next compile, whose build the customizer
/// composes, seats the identity on the row's session and carries the row out.
///
/// RED: settle the row of every identity Core answers, whatever it answered:
/// the first compile's `BuildRequired` consumes the row.
#[tokio::test]
async fn a_first_boot_row_is_consumed_only_when_core_carried_it_out() {
    let alice = identity("personal:alice");
    let row_session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: alice.clone(),
            session: row_session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let customizer = RefusesBuilds::default();

    let refused = roster_pass(&runtime, &[spec(&alice)], Some(&customizer)).await;
    assert!(
        pass_refusal(&refused[&alice]).is_some(),
        "the refused build fails the identity: {:?}",
        refused[&alice]
    );
    assert_eq!(core.session_of(&alice), None, "nothing is seated");
    let left = FirstBootManifest::read(state_dir.path())
        .expect("reads")
        .expect("Core carried nothing out, so the row stays")
        .into_rows();
    assert_eq!(
        left.iter().map(FirstBootRow::identity).collect::<Vec<_>>(),
        vec![&alice]
    );

    customizer.0.store(true, Ordering::SeqCst);
    let seated = roster_pass(&runtime, &[spec(&alice)], Some(&customizer)).await;
    assert!(
        pass_refusal(&seated[&alice]).is_none(),
        "{:?}",
        seated[&alice]
    );
    assert_eq!(
        core.session_of(&alice).as_ref(),
        Some(&row_session),
        "the identity is seated on its row's session"
    );
    assert_eq!(
        FirstBootManifest::read(state_dir.path()).expect("reads"),
        None,
        "the row Core carried out leaves the manifest"
    );
}

/// The status window: between a row's carry-out and the
/// rewrite of the manifest that drops it, the bootstrap status still lists
/// the row as pending. No reader sees "no pending row" while the row is
/// only settled in memory; Core's own host-preparation mark of the identity
/// ended in the seat's journaled step.
#[tokio::test]
async fn a_carried_out_row_reads_pending_until_the_manifest_rewrite_lands() {
    let alice = identity("personal:alice");
    let row = FirstBootRow::Resume {
        identity: alice.clone(),
        session: SessionId::new(),
    };
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), vec![row]).expect("the manifest writes");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = vec![spec(&alice)];
    runtime
        .load_first_boot_manifest()
        .await
        .expect("the manifest reads");

    let observed = Arc::new(StdMutex::new(None));
    let hook_runtime = Arc::clone(&runtime);
    let hook_observed = Arc::clone(&observed);
    runtime.set_first_boot_batch_hook(Box::new(move || {
        Box::pin(async move {
            let pending = hook_runtime
                .identity_bootstrap_status()
                .first_boot_pending
                .into_iter()
                .map(|row| row.identity)
                .collect::<Vec<_>>();
            *lock(&hook_observed) = Some(pending);
        })
    }));

    let outcomes = roster_pass(&runtime, &specs, None).await;

    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert_eq!(
        lock(&observed).clone(),
        Some(vec![alice.clone()]),
        "before the rewrite lands the row still reads pending"
    );
    assert!(
        runtime
            .identity_bootstrap_status()
            .first_boot_pending
            .is_empty(),
        "after it lands, none does"
    );
}

/// A host customizer that, while it builds `builder`'s member, sends to
/// `target` and records how the send ended.
struct SendsWhileBuilding {
    runtime: std::sync::OnceLock<std::sync::Weak<IdentityRuntime>>,
    builder: AgentIdentity,
    target: AgentIdentity,
    sent: StdMutex<Option<Result<(), String>>>,
}

#[async_trait::async_trait]
impl AgentCustomizer for SendsWhileBuilding {
    async fn customize_build(
        &self,
        context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if context.identity != self.builder {
            return Ok(());
        }
        let runtime = self
            .runtime
            .get()
            .and_then(std::sync::Weak::upgrade)
            .expect("the runtime outlives its builds");
        let sent = runtime
            .send(
                &self.target,
                &meerkat_core::ContentInput::Text("a message from a build".to_string()),
            )
            .await;
        *lock(&self.sent) = Some(sent.map(|_| ()).map_err(|error| error.to_string()));
        Ok(())
    }
}

/// A host customizer that, while it builds one identity's member, sends to
/// another identity of the same roster pass holds no pass up. The pass
/// composes the builds Core asks for with no lifecycle lock held: the send
/// declares its own target alone (carrying out the target's row) and is
/// delivered, and the pass completes. Each identity is seated once, on its
/// row's session, and the manifest ends with every row done.
#[tokio::test]
async fn a_build_that_sends_to_another_identity_of_the_step_does_not_hold_the_step() {
    let rows = resume_rows(2);
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let customizer = Arc::new(SendsWhileBuilding {
        runtime: std::sync::OnceLock::new(),
        builder: rows[0].identity().clone(),
        target: rows[1].identity().clone(),
        sent: StdMutex::new(None),
    });
    assert!(customizer.runtime.set(Arc::downgrade(&runtime)).is_ok());
    runtime.set_agent_customizer(Some(customizer.clone())).await;
    let specs = row_specs(&rows);

    let outcomes =
        tokio::time::timeout(Duration::from_secs(30), roster_pass(&runtime, &specs, None))
            .await
            .expect("the pass completes: a send from a build into the pass waits for no pass");

    for row in &rows {
        assert!(
            pass_refusal(&outcomes[row.identity()]).is_none(),
            "{}: {:?}",
            row.identity(),
            outcomes[row.identity()]
        );
        assert_eq!(
            (
                core.session_of(row.identity()).as_ref(),
                core.generation_of(row.identity())
            ),
            (Some(row.session()), Some(0)),
            "{} is seated once, on its row's session",
            row.identity()
        );
    }
    assert_eq!(manifest_rows(state_dir.path()), None, "every row is done");
    assert_eq!(
        lock(&customizer.sent).take(),
        Some(Ok(())),
        "the build's send returned, delivered"
    );
    assert_eq!(
        lock(&core.delivered).len(),
        1,
        "Core admitted the build's send"
    );
}

/// A host customizer that holds every build until `parties` builds wait.
struct BuildsMeet {
    barrier: tokio::sync::Barrier,
}

#[async_trait::async_trait]
impl AgentCustomizer for BuildsMeet {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        self.barrier.wait().await;
        Ok(())
    }
}

/// Two roster passes that planned the same identity Core does not hold
/// before either declared it with its build (both builds wait until both
/// passes asked for them) seat it once. Core seats it for the first
/// declaration and keeps it for the second, so both passes answer it bound,
/// the second on the session Core holds, and Core holds one binding.
#[tokio::test]
async fn two_passes_planned_together_seat_an_identity_once() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    runtime
        .set_agent_customizer(Some(Arc::new(BuildsMeet {
            barrier: tokio::sync::Barrier::new(2),
        })))
        .await;
    let specs = vec![spec(&alice)];

    let (first, second) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(
            roster_pass(&runtime, &specs, None),
            roster_pass(&runtime, &specs, None)
        )
    })
    .await
    .expect("both passes complete");

    let outcomes = [&first[&alice], &second[&alice]];
    assert!(
        outcomes
            .iter()
            .all(|outcome| pass_binding(outcome).is_some()),
        "both passes answer the identity bound: {outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| pass_binding(outcome).is_some_and(|(created, _)| !created))
            .count(),
        1,
        "the later pass finds the identity seated: {outcomes:?}"
    );
    assert_eq!(lock(&core.seat_calls).len(), 1, "Core seats it once");
    assert_eq!(core.generation_of(&alice), Some(0), "Core bound it once");
    assert!(core.session_of(&alice).is_some());
}

/// While a roster pass waits for its one manifest rewrite (here it is held
/// right before it), the identities whose rows it carried out are free: a
/// reset of one goes ahead at once and writes the manifest down first, so
/// Core rotates the identity only once its row is gone, and a stop then
/// leaves no row to read contradicted. A reset of the identity whose seat
/// Core refused is refused as pending: its row stays. Released, the pass
/// finds the manifest already written down to the refused row.
#[tokio::test]
async fn a_reset_while_the_pass_waits_for_its_rewrite_writes_the_row_out_first() {
    let rows = resume_rows(3);
    let reset = rows[0].identity().clone();
    let refused = rows[2].identity().clone();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore {
        refused: Some(refused.clone()),
        manifest_dir: Some(state_dir.path().to_path_buf()),
        ..SeatCore::default()
    });
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = row_specs(&rows);
    let (release, released) = oneshot::channel::<()>();
    let reached_rewrite = hold_at_rewrite(&runtime, async move {
        let _ = released.await;
    });

    let window = async {
        reached_rewrite.await.expect("the pass reaches its rewrite");
        let fresh = tokio::time::timeout(Duration::from_secs(30), runtime.reset(&reset))
            .await
            .expect("the reset waits for no pass")
            .expect("the reset goes ahead");
        let refusal = runtime.reset(&refused).await;
        let listed = manifest_rows(state_dir.path());
        assert!(release.send(()).is_ok(), "the pass waits to be released");
        (fresh, refusal, listed)
    };
    let (outcomes, (fresh, refusal, listed)) =
        tokio::join!(roster_pass(&runtime, &specs, None), window);

    assert!(
        pass_refusal(&outcomes[&reset]).is_none(),
        "{:?}",
        outcomes[&reset]
    );
    assert!(pass_refusal(&outcomes[rows[1].identity()]).is_none());
    assert!(
        pass_refusal(&outcomes[&refused]).is_some(),
        "Core refused this seat"
    );
    assert_eq!(
        lock(&core.rotations_listed).clone(),
        vec![(reset.clone(), false)],
        "Core is asked to rotate {reset} only once the manifest no longer lists its row"
    );
    assert_ne!(
        fresh.session_id(),
        Some(rows[0].session()),
        "the reset gives {reset} a fresh session"
    );
    assert!(
        matches!(
            &refusal,
            Err(IdentityRuntimeError::FirstBootRowPending { identity, operation: "reset", .. })
                if *identity == refused
        ),
        "a reset of the identity whose seat Core refused is refused as pending: {refusal:?}"
    );
    assert_eq!(
        listed,
        Some(rows[2..].to_vec()),
        "before the step's own rewrite, the reset wrote the carried-out rows out of the \
         manifest; the refused row stays"
    );
    assert_eq!(manifest_rows(state_dir.path()), Some(rows[2..].to_vec()));
    assert_eq!(pending(&runtime), vec![refused]);
}

/// A roster pass dropped after Core seated its rows and before its one
/// manifest rewrite (the request that carried the roster compile went away)
/// leaves those rows settled in this process and still listed in the
/// manifest. A reset of such an identity writes the manifest first, so Core
/// rotates the identity only once its row is gone. The next boot after a
/// stop reads the rest against Core's member history: the rows no pass
/// carried out are seated once, no identity is seated twice, the reset
/// identity keeps its fresh life (no row of it is left to read
/// contradicted), and the manifest is removed.
#[tokio::test]
async fn a_pass_dropped_before_its_rewrite_leaves_no_row_a_reset_could_contradict() {
    let rows = resume_rows(6);
    let specs = row_specs(&rows);
    let reset = rows[0].identity().clone();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore {
        manifest_dir: Some(state_dir.path().to_path_buf()),
        ..SeatCore::default()
    });
    {
        let runtime = runtime_over(Some(state_dir.path()), &core);
        // The pass seats the first three rows' identities and is dropped
        // at its rewrite; no pass carries the other three rows out.
        let reached_rewrite = hold_at_rewrite(&runtime, std::future::pending::<()>());
        tokio::select! {
            _ = roster_pass(&runtime, &specs[..3], None) => {
                panic!("the pass is held at its rewrite");
            }
            reached = reached_rewrite => reached.expect("the pass reaches its rewrite"),
        }
        for row in &rows[..3] {
            assert_eq!(
                core.session_of(row.identity()).as_ref(),
                Some(row.session()),
                "the dropped pass seated {}",
                row.identity()
            );
        }
        assert_eq!(
            runtime.first_boot_rewrites.load(Ordering::SeqCst),
            0,
            "the dropped pass never rewrote the manifest"
        );
        assert_eq!(
            manifest_rows(state_dir.path()),
            Some(rows.clone()),
            "the manifest still lists every row"
        );

        let fresh = runtime
            .reset(&reset)
            .await
            .expect("the reset of a carried-out identity goes ahead");
        assert_ne!(
            fresh.session_id(),
            Some(rows[0].session()),
            "the reset gives {reset} a fresh session"
        );
        assert_eq!(
            lock(&core.rotations_listed).clone(),
            vec![(reset.clone(), false)],
            "Core is asked to rotate {reset} only once the manifest no longer lists its row"
        );
        assert_eq!(
            manifest_rows(state_dir.path()),
            Some(rows[3..].to_vec()),
            "the reset wrote the carried-out rows out first; the rows no pass carried out stay"
        );
    }

    // The process stops; the next boot reads the manifest again.
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let outcomes = roster_pass(&runtime, &specs, None).await;

    for (identity, outcome) in &outcomes {
        assert!(
            pass_refusal(outcome).is_none(),
            "no row reads contradicted: {identity}: {outcome:?}"
        );
    }
    let calls = lock(&core.seat_calls).clone();
    assert_eq!(calls.len(), 2, "one seat call per boot");
    assert_eq!(
        calls[1],
        rows[3..]
            .iter()
            .map(|row| (row.identity().clone(), Some(row.session().clone())))
            .collect::<Vec<_>>(),
        "the next boot seats exactly the rows no step carried out"
    );
    for row in &rows[1..] {
        assert_eq!(
            (
                core.session_of(row.identity()).as_ref(),
                core.generation_of(row.identity())
            ),
            (Some(row.session()), Some(0)),
            "{} is seated once, on its row's session",
            row.identity()
        );
    }
    assert_ne!(
        core.session_of(&reset).as_ref(),
        Some(rows[0].session()),
        "{reset} keeps its fresh life"
    );
    assert_eq!(core.generation_of(&reset), Some(1));
    assert_eq!(
        lock(&core.rotations).clone(),
        vec![reset],
        "the reset's rotation is the only one"
    );
    assert_eq!(manifest_rows(state_dir.path()), None, "every row is done");
    assert!(pending(&runtime).is_empty());
}

/// The stop of a boot whose roster pass seated its rows but had not
/// rewritten the manifest yet (here the pass is held right before its
/// rewrite, then dropped with its runtime) leaves every row in the manifest.
/// The next boot reads each row against Core's member history: a seated row
/// reads done, and Core keeps its member (it binds nothing again); a row
/// whose seat Core refused is tried again; a row whose session Core holds no
/// durable copy of is refused by Core, typed; and a row Core's history
/// contradicts is refused before any Core step, with Core's binding left as
/// it is. The next boot's one rewrite keeps exactly those three rows.
#[tokio::test]
async fn a_boot_that_stops_before_its_pass_rewrite_settles_the_seated_rows_next_boot() {
    let rows = resume_rows(6);
    let specs = row_specs(&rows);
    let failing = rows[3].identity().clone();
    let unheld = rows[4].identity().clone();
    let contradicted = rows[5].identity().clone();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(state_dir.path(), rows.clone()).expect("the manifest writes");
    let core = Arc::new(SeatCore {
        refused: Some(failing.clone()),
        unheld: vec![rows[4].session().clone()],
        ..SeatCore::default()
    });
    // Core's history binds the last row's identity to another session.
    let elsewhere = SessionId::new();
    bind_live(
        &core.core,
        &contradicted,
        &meerkat_mob::ProfileName::from("personal"),
        0,
        Some(elsewhere.clone()),
    )
    .expect("bound");
    {
        let runtime = runtime_over(Some(state_dir.path()), &core);
        let reached_rewrite = hold_at_rewrite(&runtime, std::future::pending::<()>());
        tokio::select! {
            _ = roster_pass(&runtime, &specs, None) => {
                panic!("the pass is held at its rewrite");
            }
            reached = reached_rewrite => reached.expect("the pass reaches its rewrite"),
        }
        assert_eq!(
            runtime.first_boot_rewrites.load(Ordering::SeqCst),
            0,
            "the boot stops before the pass's rewrite"
        );
    }
    assert_eq!(
        manifest_rows(state_dir.path()),
        Some(rows.clone()),
        "the manifest still lists every row"
    );
    for row in &rows[..3] {
        assert_eq!(
            core.session_of(row.identity()).as_ref(),
            Some(row.session()),
            "the first boot seated {}",
            row.identity()
        );
    }

    // The next boot.
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let outcomes = roster_pass(&runtime, &specs, None).await;

    for row in &rows[..3] {
        let (created, _) = pass_binding(&outcomes[row.identity()]).unwrap_or_else(|| {
            panic!(
                "a seated row reads done: {}: {:?}",
                row.identity(),
                outcomes[row.identity()]
            )
        });
        assert!(!created, "{} is not seated again", row.identity());
        assert_eq!(
            (
                core.session_of(row.identity()).as_ref(),
                core.generation_of(row.identity())
            ),
            (Some(row.session()), Some(0)),
            "{} stays on its row's session, bound once",
            row.identity()
        );
    }
    assert!(
        pass_refusal(&outcomes[&failing]).is_some(),
        "the row whose seat Core refused fails again"
    );
    assert!(
        matches!(
            pass_refusal(&outcomes[&unheld]),
            Some(IdentityRuntimeError::FirstBootRowRefused {
                core_session: None,
                ..
            })
        ),
        "a row whose session Core holds no durable copy of is refused: {:?}",
        outcomes[&unheld]
    );
    assert!(
        matches!(
            pass_refusal(&outcomes[&contradicted]),
            Some(IdentityRuntimeError::FirstBootRowRefused {
                core_session: Some(session),
                ..
            }) if *session == elsewhere
        ),
        "a row Core's history contradicts is refused: {:?}",
        outcomes[&contradicted]
    );
    assert_eq!(
        core.session_of(&contradicted),
        Some(elsewhere),
        "Core's binding of the contradicted identity stays"
    );
    let calls = lock(&core.seat_calls).clone();
    assert_eq!(calls.len(), 2, "one seat call per boot");
    assert!(
        calls
            .iter()
            .flatten()
            .all(|(identity, _)| identity != &contradicted),
        "Core is never asked to seat the contradicted row"
    );
    assert_eq!(
        calls[1]
            .iter()
            .filter(|(identity, _)| identity == &failing)
            .count(),
        1,
        "the refused row is tried at each boot"
    );
    assert_eq!(
        manifest_rows(state_dir.path()),
        Some(rows[3..].to_vec()),
        "the next boot's rewrite keeps exactly the refused, unheld and contradicted rows"
    );
    assert_eq!(pending(&runtime), vec![failing, unheld, contradicted]);
    assert_eq!(
        runtime.first_boot_rewrites.load(Ordering::SeqCst),
        1,
        "the next boot rewrites the manifest once"
    );
}

/// A pending first-boot `Fresh` row of an identity Core retired is carried
/// out by its declaration: Core starts the identity's fresh life on a fresh
/// session (its rotation of an identity no member holds, the fresh seat of
/// its name), and nothing is created or resumed through the host. The row
/// leaves the manifest.
#[tokio::test]
async fn r64_a_first_boot_fresh_row_is_a_fresh_life_on_a_fresh_session() {
    let alice = identity("personal:alice");
    let retired_session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    let retired = bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(retired_session.clone()),
    )
    .expect("bound");
    core.core.retire(&retired);
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Fresh {
            identity: alice.clone(),
            retired_session: retired_session.clone(),
        }],
    )
    .expect("the manifest writes");
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = vec![spec(&alice)];

    let outcomes = roster_pass(&runtime, &specs, None).await;

    let (created, binding) = pass_binding(&outcomes[&alice])
        .unwrap_or_else(|| panic!("alice starts her fresh life: {:?}", outcomes[&alice]));
    assert!(created, "a fresh session");
    let session = core.session_of(&alice).expect("bound");
    assert_eq!(binding.session_id.as_ref(), Some(&session));
    assert_ne!(session, retired_session);
    assert_eq!(
        lock(&core.rotations).clone(),
        vec![alice.clone()],
        "Core's fresh life of the identity no member holds"
    );
    assert_eq!(core.creates.load(Ordering::SeqCst), 0, "no create");
    assert_eq!(core.resumes.load(Ordering::SeqCst), 0, "no resume");
    assert_eq!(
        FirstBootManifest::read(state_dir.path()).expect("reads"),
        None
    );
}

/// A rotation (`reset`, `delete_identity`) a crash interrupted is Core's to
/// finish, from its own record: the compile declares the identity Core holds
/// and asks Core for no rotation, and Meta's record of the rotation stays
/// written, for a rollback.
#[tokio::test]
async fn r114_an_interrupted_rotation_is_core_s_to_finish_and_no_compile_drives_it() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let old_session = SessionId::new();
    bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        1,
        Some(old_session.clone()),
    )
    .expect("bound");
    let runtime = runtime_over(None, &core);
    let specs = vec![spec(&alice)];
    roster_pass(&runtime, &specs, None).await;
    seed_rotation_record(&runtime, &alice, "reset", Some(1)).await;
    let rotations_before = core.rotation_calls.load(Ordering::SeqCst);

    let outcomes = roster_pass(&runtime, &specs, None).await;

    let (created, _) =
        pass_binding(&outcomes[&alice]).unwrap_or_else(|| panic!("kept: {:?}", outcomes[&alice]));
    assert!(!created, "Core keeps the member it holds");
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        rotations_before,
        "the compile asks Core for no rotation"
    );
    assert_eq!(core.generation_of(&alice), Some(1));
    assert_eq!(core.session_of(&alice), Some(old_session));
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "Meta's record of the rotation stays written"
    );
}

/// Meta's retire releases the member: Core keeps it
/// seated on the same session at the same generation, so its saved delivery
/// scopes stay valid, and nothing is retired.
#[tokio::test]
async fn r66_retire_releases_the_member_and_keeps_its_session_and_generation() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let session = SessionId::new();
    let runtime = runtime_over(None, &core);
    crate::identity_first::core_test_bridge::register_live(
        &runtime,
        &core.core,
        spec(&alice),
        1,
        session.clone(),
    )
    .await
    .expect("registered live");

    runtime.retire(&alice).await.expect("retired");

    assert_eq!(lock(&core.releases).clone(), vec![alice.clone()]);
    assert!(
        core.core.live_member(&alice).expect("reads").is_some(),
        "still a member"
    );
    assert_eq!(core.session_of(&alice), Some(session));
    assert_eq!(core.generation_of(&alice), Some(1), "no generation advance");
}

/// A retire is a release, and Core refuses a release, retryably, while the
/// member is being woken or has work in flight. Both retire verbs answer the
/// typed retryable refusal naming the member's session, and nothing is
/// interrupted: Core still holds the member live on the same session at the
/// same generation, and nothing was released. Each goes ahead once Core
/// releases the member, the scoped one with the same scope.
#[tokio::test]
async fn a_retire_core_refuses_while_the_member_is_busy_is_typed_retryable_and_interrupts_nothing()
{
    let alice = identity("personal:alice");
    let core = Arc::new(CoreReadsBridge::default());
    let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory().expect("store")),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "seat-rows".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(core.clone()),
        default_timeout: None,
    }));
    let session = SessionId::new();
    register_live(&runtime, &core.core, spec(&alice), 1, session.clone())
        .await
        .expect("registered live");
    let scope = runtime
        .capture_delivery_scope(&alice)
        .await
        .expect("the live scope");
    core.refuse_release_of(&alice);

    let retired = runtime.retire(&alice).await;
    let scoped = runtime.retire_at_scope_tracked(&alice, &scope).await;

    match &retired {
        Err(IdentityRuntimeError::IdentityWakeRetryable {
            identity,
            session_id,
            ..
        }) => {
            assert_eq!(identity, &alice);
            assert_eq!(session_id.as_ref(), Some(&session));
        }
        other => panic!("expected the typed retryable refusal, got {other:?}"),
    }
    match &scoped {
        Err(crate::identity_first::ScopedRetireError::Retire(
            IdentityRuntimeError::IdentityWakeRetryable {
                identity,
                session_id,
                ..
            },
        )) => {
            assert_eq!(identity, &alice);
            assert_eq!(session_id.as_ref(), Some(&session));
        }
        other => panic!("expected the scoped retire's typed retryable refusal, got {other:?}"),
    }
    assert!(core.releases().is_empty(), "nothing was released");
    let live = core
        .core
        .live_member(&alice)
        .expect("reads")
        .expect("still live");
    assert_eq!(live.session_id, Some(session));
    assert_eq!(
        core.core
            .last_member_binding(&alice)
            .expect("reads")
            .map(|binding| binding.generation().get()),
        Some(1),
        "no generation advance"
    );

    // Once Core releases the member, the same retires go ahead.
    core.allow_release_of(&alice);
    runtime
        .retire(&alice)
        .await
        .expect("the retried retire goes ahead");
    runtime
        .retire_at_scope_tracked(&alice, &scope)
        .await
        .expect("the retried scoped retire goes ahead: the release kept the incarnation");
    assert_eq!(core.releases(), vec![alice.clone(), alice]);
}

/// Source guard: the identity runtime keeps no wake policy of
/// its own. No production path materializes a member's peers, keeps a
/// materialization backoff, holds run starts to keep a member dormant, or
/// decides a wake from a profile's `external_addressable` flag: Core decides
/// every materialization.
///
/// Each file is read whole, as code: comments and literals are blanked, and
/// every `#[cfg(test)]` module is dropped, so a test module anywhere in a
/// file hides nothing after it, and a default configuration a string
/// spells out is no wake decision. The files are the identity runtime, the
/// bridge, the build preparation, the customizer tools, and the runtime's
/// composition: the mob handle runtime, the unified runtime and the RPC
/// gateway.
#[test]
fn r68_f9_the_identity_runtime_keeps_no_wake_policy_of_its_own() {
    let sources = [
        ("identity_first/runtime.rs", include_str!("../runtime.rs")),
        (
            "identity_first/runtime/declare.rs",
            include_str!("declare.rs"),
        ),
        (
            "identity_first/runtime/records.rs",
            include_str!("records.rs"),
        ),
        (
            "identity_first/runtime/build_preparation.rs",
            include_str!("build_preparation.rs"),
        ),
        (
            "identity_first/runtime/tool_grant_seat.rs",
            include_str!("tool_grant_seat.rs"),
        ),
        (
            "identity_first/orchestrator.rs",
            include_str!("../orchestrator.rs"),
        ),
        ("identity_first/bridge.rs", include_str!("../bridge.rs")),
        (
            "identity_first/build_preparer.rs",
            include_str!("../build_preparer.rs"),
        ),
        (
            "identity_first/customizer_tools.rs",
            include_str!("../customizer_tools.rs"),
        ),
        (
            "mob_handle_runtime.rs",
            include_str!("../../mob_handle_runtime.rs"),
        ),
        ("rpc_gateway.rs", include_str!("../../rpc_gateway.rs")),
        (
            "unified_runtime/bootstrap_completion.rs",
            include_str!("../../unified_runtime/bootstrap_completion.rs"),
        ),
        (
            "unified_runtime/builder.rs",
            include_str!("../../unified_runtime/builder.rs"),
        ),
        (
            "unified_runtime/console_events.rs",
            include_str!("../../unified_runtime/console_events.rs"),
        ),
        (
            "unified_runtime/continuity_mirror.rs",
            include_str!("../../unified_runtime/continuity_mirror.rs"),
        ),
        (
            "unified_runtime/continuity_mirror_bigquery.rs",
            include_str!("../../unified_runtime/continuity_mirror_bigquery.rs"),
        ),
        (
            "unified_runtime/cross_mob.rs",
            include_str!("../../unified_runtime/cross_mob.rs"),
        ),
        (
            "unified_runtime/cross_mob_routes.rs",
            include_str!("../../unified_runtime/cross_mob_routes.rs"),
        ),
        (
            "unified_runtime/edge_reconcile.rs",
            include_str!("../../unified_runtime/edge_reconcile.rs"),
        ),
        (
            "unified_runtime/edge_types.rs",
            include_str!("../../unified_runtime/edge_types.rs"),
        ),
        (
            "unified_runtime/event_log.rs",
            include_str!("../../unified_runtime/event_log.rs"),
        ),
        (
            "unified_runtime/http.rs",
            include_str!("../../unified_runtime/http.rs"),
        ),
        (
            "unified_runtime/implicit_delegate_retirement.rs",
            include_str!("../../unified_runtime/implicit_delegate_retirement.rs"),
        ),
        (
            "unified_runtime/in_flight_drain.rs",
            include_str!("../../unified_runtime/in_flight_drain.rs"),
        ),
        (
            "unified_runtime/lifecycle.rs",
            include_str!("../../unified_runtime/lifecycle.rs"),
        ),
        (
            "unified_runtime/live_compose.rs",
            include_str!("../../unified_runtime/live_compose.rs"),
        ),
        (
            "unified_runtime/mob_entry.rs",
            include_str!("../../unified_runtime/mob_entry.rs"),
        ),
        (
            "unified_runtime/mob_events.rs",
            include_str!("../../unified_runtime/mob_events.rs"),
        ),
        (
            "unified_runtime/mob_ops.rs",
            include_str!("../../unified_runtime/mob_ops.rs"),
        ),
        (
            "unified_runtime/mob_stop.rs",
            include_str!("../../unified_runtime/mob_stop.rs"),
        ),
        (
            "unified_runtime/mod.rs",
            include_str!("../../unified_runtime/mod.rs"),
        ),
        (
            "unified_runtime/module_ops.rs",
            include_str!("../../unified_runtime/module_ops.rs"),
        ),
        (
            "unified_runtime/types.rs",
            include_str!("../../unified_runtime/types.rs"),
        ),
    ];
    for (file, source) in sources {
        let production = production_code(source);
        assert!(
            !production.trim().is_empty(),
            "{file}: no production code was read"
        );
        for needle in WAKE_POLICY_NEEDLES {
            assert!(
                !production.contains(needle),
                "{file} names `{needle}`: Meta must not keep a wake policy of its own"
            );
        }
    }
}

/// The guard above reads what it should: code outside test modules, and
/// nothing else. A needle in a comment, in a string, or in a `#[cfg(test)]`
/// module (inline, with further attributes, or out of line) is no
/// production code; a needle after such a module is; and braces inside
/// literals end nothing.
#[test]
fn the_wake_policy_guard_reads_production_code_only() {
    let source = r##"
fn before() {
    let braces = r#"}{"#;
    let brace = '{';
    let text = "} materialization_backoff {";
    let label: &'static str = "}";
}
// hydrate_peer_topology in a comment is no code.
/* a block comment /* nested */ materialize_reachable_peers */
#[cfg(test)]
#[path = "elsewhere_tests.rs"]
mod elsewhere_tests;
#[cfg(test)]
#[allow(clippy::panic)]
pub(crate) mod tests {
    fn helper() {
        let brace = "}";
        let raw = r#"{"#;
        hold_restored_member_run_starts();
    }
}
fn after() {
    external_addressable();
}
"##;
    let production = production_code(source);

    assert!(production.contains("fn before()"));
    assert!(
        production.contains("external_addressable"),
        "code after a test module is production code: {production}"
    );
    for absent in [
        "materialization_backoff",
        "hydrate_peer_topology",
        "materialize_reachable_peers",
        "hold_restored_member_run_starts",
        "elsewhere_tests",
    ] {
        assert!(
            !production.contains(absent),
            "`{absent}` is no production code: {production}"
        );
    }
}

/// The names a wake policy of Meta's own would use.
const WAKE_POLICY_NEEDLES: [&str; 5] = [
    "materialize_reachable_peers",
    "hydrate_peer_topology",
    "materialization_backoff",
    "hold_restored_member_run_starts",
    "external_addressable",
];

/// The production code of `source`, as code: comments and literals blanked
/// to spaces, and every `#[cfg(test)]` module removed, inline or out of line.
fn production_code(source: &str) -> String {
    const TEST_GATE: &[u8] = b"#[cfg(test)]";
    let code = code_only(source);
    let mut kept = Vec::with_capacity(code.len());
    let mut copied = 0;
    let mut at = 0;
    while let Some(start) = find_from(&code, TEST_GATE, at) {
        match test_module_end(&code, start + TEST_GATE.len()) {
            Some(end) => {
                kept.extend_from_slice(&code[copied..start]);
                copied = end;
                at = end;
            }
            None => at = start + 1,
        }
    }
    kept.extend_from_slice(&code[copied..]);
    String::from_utf8_lossy(&kept).into_owned()
}

/// [`production_code`] with its comments and strings kept: the source text
/// outside its test modules.
fn production_text(source: &str) -> String {
    const TEST_GATE: &[u8] = b"#[cfg(test)]";
    let code = code_only(source);
    let raw = source.as_bytes();
    let mut kept = Vec::with_capacity(raw.len());
    let mut copied = 0;
    let mut at = 0;
    while let Some(start) = find_from(&code, TEST_GATE, at) {
        match test_module_end(&code, start + TEST_GATE.len()) {
            Some(end) => {
                kept.extend_from_slice(&raw[copied..start]);
                copied = end;
                at = end;
            }
            None => at = start + 1,
        }
    }
    kept.extend_from_slice(&raw[copied..]);
    String::from_utf8_lossy(&kept).into_owned()
}

/// `source` with every comment and every string, raw string and character
/// literal blanked to spaces (newlines kept), byte for byte: what is left is
/// the code, at the same offsets.
fn code_only(source: &str) -> Vec<u8> {
    let bytes = source.as_bytes();
    let mut code = bytes.to_vec();
    let mut at = 0;
    while at < bytes.len() {
        let end = match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                find_from(bytes, b"\n", at).unwrap_or(bytes.len())
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => block_comment_end(bytes, at),
            b'"' => string_end(bytes, at),
            b'r' | b'b' => match raw_string_end(bytes, at) {
                Some(end) => end,
                None => {
                    at += 1;
                    continue;
                }
            },
            b'\'' => match char_literal_end(source, at) {
                Some(end) => end,
                None => {
                    at += 1;
                    continue;
                }
            },
            _ => {
                at += 1;
                continue;
            }
        };
        for byte in &mut code[at..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        at = end;
    }
    code
}

/// The first position of `needle` in `haystack` at or after `from`.
fn find_from(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| from + position)
}

/// Where the block comment opening at `from` ends: block comments nest.
fn block_comment_end(bytes: &[u8], from: usize) -> usize {
    let mut depth = 0_usize;
    let mut at = from;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if bytes[at..].starts_with(b"*/") {
            depth = depth.saturating_sub(1);
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    bytes.len()
}

/// Where the string literal opening at `at` ends: after its closing quote.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let mut end = at + 1;
    while let Some(byte) = bytes.get(end) {
        match byte {
            b'\\' => end += 2,
            b'"' => return end + 1,
            _ => end += 1,
        }
    }
    bytes.len()
}

/// Where the raw string literal (`r"..."`, `r#"..."#`, `br"..."`) opening at
/// `at` ends, or `None` when none opens there: a raw identifier such as
/// `r#type`, or an identifier that ends in `r` or `b`.
fn raw_string_end(bytes: &[u8], at: usize) -> Option<usize> {
    if at
        .checked_sub(1)
        .and_then(|before| bytes.get(before))
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        return None;
    }
    let mut quote = at;
    if bytes.get(quote) == Some(&b'b') {
        quote += 1;
    }
    if bytes.get(quote) != Some(&b'r') {
        return None;
    }
    quote += 1;
    let hashes = bytes
        .get(quote..)?
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();
    quote += hashes;
    if bytes.get(quote) != Some(&b'"') {
        return None;
    }
    let mut closing = vec![b'"'];
    closing.extend(std::iter::repeat_n(b'#', hashes));
    Some(find_from(bytes, &closing, quote + 1).map_or(bytes.len(), |close| close + closing.len()))
}

/// Where the character literal opening at `at` ends, or `None` when the
/// quote opens a lifetime or a label.
fn char_literal_end(source: &str, at: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes.get(at + 1) == Some(&b'\\') {
        // An escape ('\'', '\n', '\u{..}'): the literal ends at the first
        // quote after the escaped character.
        return find_from(bytes, b"'", at + 3).map(|close| close + 1);
    }
    let width = source.get(at + 1..)?.chars().next()?.len_utf8();
    (bytes.get(at + 1 + width) == Some(&b'\'')).then_some(at + 2 + width)
}

/// Where the item a `#[cfg(test)]` that ends at `from` gates ends, when
/// that item is a module: after its `;` (out of line) or after the brace
/// that closes its body. `None` when the gated item is no module.
fn test_module_end(code: &[u8], from: usize) -> Option<usize> {
    let mut at = skip_whitespace(code, from);
    // Further attributes of the same item.
    while code.get(at) == Some(&b'#') {
        at = skip_whitespace(code, matching_close(code, at + 1, b'[', b']')?);
    }
    // Its visibility.
    if code.get(at..)?.starts_with(b"pub") {
        at = skip_whitespace(code, at + 3);
        if code.get(at) == Some(&b'(') {
            at = skip_whitespace(code, matching_close(code, at, b'(', b')')?);
        }
    }
    if !code.get(at..)?.starts_with(b"mod")
        || !code.get(at + 3).is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    at += 3;
    // The module's name, then its `;` or its body.
    while code.get(at).is_some_and(|byte| {
        byte.is_ascii_whitespace() || byte.is_ascii_alphanumeric() || *byte == b'_'
    }) {
        at += 1;
    }
    match code.get(at)? {
        b';' => Some(at + 1),
        b'{' => matching_close(code, at, b'{', b'}'),
        _ => None,
    }
}

/// The position just after the `close` that matches the `open` at `at`.
fn matching_close(code: &[u8], at: usize, open: u8, close: u8) -> Option<usize> {
    if code.get(at) != Some(&open) {
        return None;
    }
    let mut depth = 0_usize;
    for (offset, byte) in code.get(at..)?.iter().enumerate() {
        if *byte == open {
            depth += 1;
        } else if *byte == close {
            depth -= 1;
            if depth == 0 {
                return Some(at + offset + 1);
            }
        }
    }
    None
}

/// The first position at or after `at` that is no whitespace.
fn skip_whitespace(code: &[u8], at: usize) -> usize {
    code.get(at..).map_or(at, |rest| {
        at + rest
            .iter()
            .take_while(|byte| byte.is_ascii_whitespace())
            .count()
    })
}

/// When Core's entry of an identity's name cannot be read, the identity's
/// status is a typed refusal, never a guess: a member that may be Broken
/// never reads `active`.
#[tokio::test]
async fn r67_an_unreadable_broken_member_list_never_reads_active() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        entry_read_fails: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    crate::identity_first::core_test_bridge::register_live(
        &runtime,
        &core.core,
        spec(&alice),
        1,
        SessionId::new(),
    )
    .await
    .expect("registered live");

    match runtime.status(&alice).await {
        Err(IdentityRuntimeError::IdentityHistoryUnavailable { detail, .. }) => {
            assert!(detail.contains("Core's entry"), "{detail}");
        }
        other => panic!("expected a typed history refusal, got {other:?}"),
    }
}

/// The cross-mob door: an internal-only identity refuses a send through its
/// identity door exactly as it refuses an external `meta/send_message`
/// (`NotAddressable`), before any Core step, so a cross-mob send or inject
/// that names it delivers nothing.
#[tokio::test]
async fn an_internal_only_identity_refuses_a_cross_mob_send_as_an_external_send() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let mut internal = spec(&alice);
    internal.addressability = AgentAddressability::InternalOnly;
    crate::identity_first::core_test_bridge::register_live(
        &runtime,
        &core.core,
        internal,
        1,
        SessionId::new(),
    )
    .await
    .expect("registered live");
    let content = meerkat_core::ContentInput::Text("hello".to_string());

    let cross_mob = runtime
        .send_through_identity_door(&alice, alice.as_str(), &content, None)
        .await;
    let external = runtime
        .send_with_mode_and_interaction_tracked(&alice, &content, HandlingMode::Queue, None)
        .await;

    assert!(
        matches!(cross_mob, Err(IdentityRuntimeError::NotAddressable(_))),
        "{cross_mob:?}"
    );
    assert!(
        matches!(external, Err(IdentityRuntimeError::NotAddressable(_))),
        "{external:?}"
    );
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0);
    assert!(lock(&core.seat_calls).is_empty(), "nothing reached Core");
}

/// A spec placed on a host no gateway has bound.
fn placed(identity: &AgentIdentity) -> DurableAgentSpec {
    DurableAgentSpec {
        placement: Some(meerkat_contracts::WireHostRef(
            "remote-member-host".to_string(),
        )),
        ..spec(identity)
    }
}

/// Placed and externally bound identities under the default pass
/// (`eager_materialize`): a placed identity Core does not hold has no
/// Dormant phase, so the pass creates it through its host, as 0.9.5's
/// default did, and a host that refuses it refuses it at the pass, typed.
/// The other identities are seated as ever.
#[tokio::test]
async fn the_default_pass_creates_a_placed_identity_through_its_host() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let placed_identity = identity("personal:placed");
    let local = identity("personal:local");
    let specs = vec![placed(&placed_identity), spec(&local)];

    let result = crate::identity_first::orchestrator::restore_flow(&runtime, &specs, None, None)
        .await
        .expect("the pass runs");

    assert_eq!(
        core.creates.load(Ordering::SeqCst),
        1,
        "the pass creates the placed identity through its host"
    );
    assert!(
        matches!(
            result.outcomes.get(&placed_identity),
            Some(crate::identity_first::orchestrator::RestoreOutcome::Refused(error))
                if error.to_string().contains(HOST_NOT_BOUND)
        ),
        "Core's denial of the unbound host is the placed identity's own refusal: {:?}",
        result.outcomes.get(&placed_identity)
    );
    let seated = lock(&core.seat_calls)
        .iter()
        .flatten()
        .map(|(identity, _)| identity.clone())
        .collect::<Vec<_>>();
    assert_eq!(seated, vec![local], "the local identity is seated");
}

/// Placed and externally bound identities under the explicit lazy modes: as
/// in 0.9.5, the pass leaves a placed identity Core does not hold for its
/// first use. Nothing is created at the pass, the identity reads dormant
/// (never broken while its host is not bound), and its first use creates it
/// through its host. The other identities are seated as under the default.
#[tokio::test]
async fn a_lazy_pass_leaves_a_placed_identity_for_its_first_use() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let placed_identity = identity("personal:placed");
    let local = identity("personal:local");
    let specs = vec![placed(&placed_identity), spec(&local)];

    let result = crate::identity_first::orchestrator::lazy_register_flow(&runtime, &specs, None)
        .await
        .expect("the pass runs");

    assert_eq!(
        core.creates.load(Ordering::SeqCst),
        0,
        "the lazy pass creates nothing through a host"
    );
    assert!(
        matches!(
            result.outcomes.get(&placed_identity),
            Some(crate::identity_first::orchestrator::RestoreOutcome::Dormant { .. })
        ),
        "the placed identity waits for its first use: {:?}",
        result.outcomes.get(&placed_identity)
    );
    let seated = lock(&core.seat_calls)
        .iter()
        .flatten()
        .map(|(identity, _)| identity.clone())
        .collect::<Vec<_>>();
    assert_eq!(seated, vec![local], "the local identity is seated");
    assert_eq!(
        runtime
            .status(&placed_identity)
            .await
            .expect("the placed identity's status")
            .state,
        IdentityLifecycleState::Dormant,
        "the placed identity reads dormant, not broken"
    );

    // Its first use creates it through its host, which this mob has not
    // bound: Core denies the create.
    let first_use = runtime.materialize(&placed_identity).await;
    assert!(
        first_use
            .as_ref()
            .is_err_and(|error| error.to_string().contains(HOST_NOT_BOUND)),
        "Core's denial of the unbound host is the first use's refusal: {:?}",
        first_use.err()
    );
    assert_eq!(
        core.creates.load(Ordering::SeqCst),
        1,
        "the first use creates the placed identity through its host"
    );
}

/// A placed identity Core holds no member of, with a pending first-boot
/// `Resume` row: Core's declared apply answers it hosted on its first use and
/// leaves the row to the host's own creation, which carries it out. The
/// default pass's create resumes the row's session (its history kept) and
/// settles the row, and so does the first use after a lazy pass. Nothing is
/// created fresh in its place.
///
/// RED on the old tree: the hosted create made a fresh member (here Core
/// denies it, `host is not bound in this mob`), ignored the row's session,
/// and left the row pending, so the next compile read it contradicted.
#[tokio::test]
async fn a_hosted_create_carries_out_the_identitys_first_boot_resume_row() {
    for first_use in [false, true] {
        let placed_identity = identity("personal:placed");
        let session = SessionId::new();
        let state_dir = tempfile::tempdir().expect("state dir");
        FirstBootManifest::write_new(
            state_dir.path(),
            vec![FirstBootRow::Resume {
                identity: placed_identity.clone(),
                session: session.clone(),
            }],
        )
        .expect("the manifest writes");
        let core = Arc::new(SeatCore {
            resumes_onto_session: true,
            ..SeatCore::default()
        });
        let runtime = runtime_over(Some(state_dir.path()), &core);
        let specs = vec![placed(&placed_identity)];

        let created = if first_use {
            let result =
                crate::identity_first::orchestrator::lazy_register_flow(&runtime, &specs, None)
                    .await
                    .expect("the lazy pass runs");
            assert!(
                matches!(
                    result.outcomes.get(&placed_identity),
                    Some(crate::identity_first::orchestrator::RestoreOutcome::Dormant { .. })
                ),
                "the lazy pass leaves the placed identity for its first use: {:?}",
                result.outcomes.get(&placed_identity)
            );
            runtime
                .materialize(&placed_identity)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        } else {
            let result =
                crate::identity_first::orchestrator::restore_flow(&runtime, &specs, None, None)
                    .await
                    .expect("the pass runs");
            match result.outcomes.get(&placed_identity) {
                Some(crate::identity_first::orchestrator::RestoreOutcome::Created {
                    binding,
                    ..
                }) => {
                    assert_eq!(binding.session_id.as_ref(), Some(&session));
                    Ok(())
                }
                other => Err(format!("{other:?}")),
            }
        };

        let path = if first_use {
            "first use"
        } else {
            "default pass"
        };
        assert_eq!(
            created,
            Ok(()),
            "{path}: the hosted create resumes the row's session"
        );
        assert_eq!(
            (
                core.creates.load(Ordering::SeqCst),
                core.resumes.load(Ordering::SeqCst)
            ),
            (0, 1),
            "{path}: one resume, and no fresh create"
        );
        assert_eq!(
            core.session_of(&placed_identity).as_ref(),
            Some(&session),
            "{path}: Core binds the identity on the row's session"
        );
        assert_eq!(
            manifest_rows(state_dir.path()),
            None,
            "{path}: the row is settled and the manifest goes"
        );
        assert!(pending(&runtime).is_empty(), "{path}: no row is pending");
    }
}

/// A placed identity whose pending first-boot `Resume` row names a session
/// Core holds no durable copy of: the hosted create is the row's typed
/// refusal, nothing is created in its place, and the row stays pending.
///
/// RED on the old tree: the hosted create made a fresh member over the row
/// (here Core denies it, `host is not bound in this mob`).
#[tokio::test]
async fn a_hosted_create_over_a_first_boot_row_core_holds_no_copy_of_is_refused() {
    let placed_identity = identity("personal:placed");
    let session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: placed_identity.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore {
        resumes_onto_session: true,
        unheld: vec![session.clone()],
        ..SeatCore::default()
    });
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = vec![placed(&placed_identity)];

    let result = crate::identity_first::orchestrator::restore_flow(&runtime, &specs, None, None)
        .await
        .expect("the pass runs");

    match result.outcomes.get(&placed_identity) {
        Some(crate::identity_first::orchestrator::RestoreOutcome::Refused(error)) => assert!(
            matches!(
                error.as_ref(),
                IdentityRuntimeError::FirstBootRowRefused {
                    identity,
                    kind: crate::identity_first::first_boot_manifest::FirstBootRowKind::Resume,
                    manifest_session,
                    core_session: None,
                    ..
                } if *identity == placed_identity && *manifest_session == session
            ),
            "{error:?}"
        ),
        other => panic!("the row's typed refusal is the identity's outcome: {other:?}"),
    }
    assert_eq!(
        core.creates.load(Ordering::SeqCst),
        0,
        "nothing is created in the row's place"
    );
    assert_eq!(
        core.session_of(&placed_identity),
        None,
        "Core binds nothing"
    );
    assert_eq!(
        pending(&runtime),
        vec![placed_identity],
        "the row stays pending"
    );
}

/// The member id Meta hands the mob as host-pending for `identity`.
fn member_id(identity: &AgentIdentity) -> meerkat_mob::AgentIdentity {
    crate::member_comms_id::roster_member_id_for_identity(identity.as_str())
}

fn text(content: &str) -> meerkat_core::ContentInput {
    meerkat_core::ContentInput::Text(content.to_string())
}

/// A first-boot `Resume` row whose session Core keeps archived (a directory
/// an earlier release wrote, whose members it retired): Core's declaration
/// revives the identity on that session, Dormant, with nothing built, and
/// that seat ends the host preparation Meta asked Core for at start. The row
/// is done, and the identity's next delivery goes through.
#[tokio::test]
async fn an_archived_first_boot_session_revived_dormant_ends_its_host_preparation() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: alice.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        admits_deliveries: true,
        ..SeatCore::default()
    });
    lock(&core.host_pending).insert(alice.clone());
    let runtime = runtime_over(Some(state_dir.path()), &core);

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;

    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert_eq!(
        core.session_of(&alice),
        Some(session.clone()),
        "the identity is seated on its own session"
    );
    assert_eq!(
        core.builds.load(Ordering::SeqCst),
        0,
        "the revival builds nothing"
    );
    assert!(
        lock(&core.materialized).is_empty(),
        "the revival is Dormant"
    );
    assert!(
        !lock(&core.host_pending).contains(&alice),
        "the declaration ended the host preparation Meta asked for"
    );
    assert!(
        manifest_rows(state_dir.path()).is_none(),
        "the row is done and the manifest gone"
    );
    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the identity's next delivery goes through");
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
}

/// A runtime whose Core retired `identity`'s built member at generation 0
/// and keeps its session archived, as Core does once it retired a built
/// member: the identity's next declaration revives it on that session.
/// Answers Core, the runtime and the session.
async fn retired_on_archived_session(
    identity: &AgentIdentity,
) -> (Arc<SeatCore>, Arc<IdentityRuntime>, SessionId) {
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let runtime_id = register_live(&runtime, &core.core, spec(identity), 0, session.clone())
        .await
        .expect("registered live");
    core.core.retire(&runtime_id);
    (core, runtime, session)
}

/// An explicit materialization (a warm materializes the same way) of an
/// identity whose built member Core retired: the materialization's
/// declaration has Core revive the identity on its archived session, Dormant
/// and unbuilt, and Core's wake then builds it. The member is built once,
/// by the wake, and nothing is released.
#[tokio::test]
async fn a_materialization_over_an_archived_session_builds_the_member_once() {
    let alice = identity("personal:alice");
    let (core, runtime, session) = retired_on_archived_session(&alice).await;

    let scope = runtime
        .materialize(&alice)
        .await
        .expect("the materialization succeeds")
        .expect("a session-backed member has a delivery scope");

    assert_eq!(scope.session_id(), &session, "the member keeps its session");
    assert_eq!(
        scope.generation(),
        meerkat_mob::Generation::new(1),
        "at the next generation"
    );
    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "Meta resumes nothing: Core's declaration revives the identity"
    );
    assert!(lock(&core.releases).is_empty(), "nothing is released");
    assert_eq!(
        core.wakes.load(Ordering::SeqCst),
        1,
        "Core's wake is asked once"
    );
    assert_eq!(
        core.builds.load(Ordering::SeqCst),
        1,
        "the member is built once, by the wake"
    );
}

/// A respawn of a built member: Core retires it and keeps its session
/// archived, the respawn's declaration has Core revive the identity on that
/// session, and the respawn's wake builds it. The respawn builds the member
/// once and releases nothing.
#[tokio::test]
async fn a_respawn_of_a_built_member_builds_it_once() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    let built = core.builds.load(Ordering::SeqCst);
    assert_eq!(built, 1, "the member's first build");

    let scope = runtime
        .respawn(&alice)
        .await
        .expect("the respawn succeeds")
        .expect("a session-backed member has a delivery scope");

    assert_eq!(
        scope.session_id(),
        &session,
        "the respawn keeps the session"
    );
    assert_eq!(
        scope.generation(),
        meerkat_mob::Generation::new(1),
        "at the next generation"
    );
    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "Meta resumes nothing: Core's declaration revives the identity"
    );
    assert!(lock(&core.releases).is_empty(), "nothing is released");
    assert_eq!(
        core.builds.load(Ordering::SeqCst) - built,
        1,
        "the respawn builds the member once, by its wake"
    );
}

/// A respawn of a built member tells the agent customizer `after_create`
/// once, from the lifecycle projection, with the session the respawn keeps:
/// the archived session its declaration has Core revive the identity on,
/// never a fresh one. Counted from the projection's settle before the
/// respawn, the customizer hears of one seat only, the respawn's. The build
/// half of the same respawn is `a_respawn_of_a_built_member_builds_it_once`.
#[tokio::test]
async fn a_respawn_of_a_built_member_tells_after_create_once_of_the_session_it_keeps() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    // As the identity context that serves a runtime binds it.
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    runtime.settle_lifecycle_projection().await;
    let told_before = customizer.told().len();

    let scope = runtime
        .respawn(&alice)
        .await
        .expect("the respawn succeeds")
        .expect("a session-backed member has a delivery scope");
    runtime.settle_lifecycle_projection().await;

    assert_eq!(
        scope.session_id(),
        &session,
        "the respawn keeps the session"
    );
    assert_eq!(
        scope.generation(),
        meerkat_mob::Generation::new(1),
        "at the next generation"
    );
    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "the respawn's declaration has Core revive the identity on its archived session: \
         Meta resumes nothing"
    );
    let told = customizer.told();
    assert_eq!(
        told[told_before..],
        [(alice, session)],
        "the respawn tells after_create once, of the session it keeps: {told:?}"
    );
}

/// A host customizer that answers every build with one model, temperature,
/// label, context and additional instruction, or refuses it.
struct AnswersBuilds {
    refuse: AtomicBool,
}

#[async_trait::async_trait]
impl AgentCustomizer for AnswersBuilds {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(crate::identity_first::CustomizerError::BuildFailed(
                "the host refuses the build".to_string(),
            ));
        }
        draft.model = Some("answered-model".to_string());
        draft.provider_params = Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                temperature: Some(0.75),
                ..Default::default()
            },
        );
        draft
            .labels
            .insert("answer".to_string(), "current".to_string());
        draft.app_context = Some(serde_json::json!({ "answer": "current" }));
        draft.additional_instructions = vec!["the current answer".to_string()];
        Ok(())
    }
}

/// The step that ends a roster identity's incarnation for its successor on
/// the same session composes the seat's build with the host's customizer
/// and asks Core for its one-step successor with it, whatever the cause: a
/// respawn, a reload's fallback, and a maintenance rebuild, which names its
/// compaction floor change. Core is handed the customizer's current answer
/// (its model, provider parameters, labels, context and additional
/// instructions), and nothing is retired: Core seated the successor. A build
/// the host refuses refuses the step before Core is asked. Over a bridge
/// without the step the incarnation is retired, and the caller's wake seats
/// the identity.
#[tokio::test]
async fn a_roster_identitys_incarnation_ends_through_cores_one_step_successor() {
    let alice = identity("personal:alice");
    let floor = std::num::NonZeroU64::new(4096).expect("a non-zero floor");
    for (cause, floor_change) in [
        (created::SuccessorCause::Respawn, None),
        (created::SuccessorCause::Reload, None),
        (
            created::SuccessorCause::CompactionFloor(Some(floor)),
            Some(Some(floor)),
        ),
        (created::SuccessorCause::CompactionFloor(None), Some(None)),
    ] {
        let core = Arc::new(SeatCore {
            one_step_successor: true,
            ..SeatCore::default()
        });
        let runtime = runtime_over(None, &core);
        runtime
            .set_agent_customizer(Some(Arc::new(AnswersBuilds {
                refuse: AtomicBool::new(false),
            }) as Arc<dyn AgentCustomizer>))
            .await;
        register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        let live = runtime
            .core_live_member(&alice)
            .await
            .expect("Core's live member reads")
            .expect("the identity has a live member");

        let seated = runtime
            .end_incarnation_for_successor_locked(&alice, &live, cause, "row")
            .await
            .expect("the incarnation ends")
            .successor_seated;

        assert!(seated, "{cause:?}: Core seated the successor");
        let successors = lock(&core.successors).clone();
        let [(asked, Some(draft), asked_floor)] = successors.as_slice() else {
            panic!("{cause:?}: one successor, with the host's composed build: {successors:?}");
        };
        assert_eq!(asked, &alice, "{cause:?}");
        assert_eq!(
            asked_floor, &floor_change,
            "{cause:?}: the cause's floor change"
        );
        assert_eq!(
            draft.model.as_deref(),
            Some("answered-model"),
            "{cause:?}: model"
        );
        assert_eq!(
            draft
                .provider_params
                .as_ref()
                .and_then(|params| params.temperature),
            Some(0.75),
            "{cause:?}: provider parameters"
        );
        assert_eq!(
            draft.labels.get("answer").map(String::as_str),
            Some("current"),
            "{cause:?}: labels"
        );
        assert_eq!(
            draft.app_context,
            Some(serde_json::json!({ "answer": "current" })),
            "{cause:?}: context"
        );
        assert_eq!(
            draft.additional_instructions,
            vec!["the current answer".to_string()],
            "{cause:?}: additional instructions"
        );
        assert!(
            core.core
                .live_member(&alice)
                .expect("the double's member reads")
                .is_some(),
            "{cause:?}: nothing was retired"
        );
    }

    // A build the host refuses: the step is refused before Core is asked.
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    runtime
        .set_agent_customizer(Some(Arc::new(AnswersBuilds {
            refuse: AtomicBool::new(true),
        }) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let live = runtime
        .core_live_member(&alice)
        .await
        .expect("Core's live member reads")
        .expect("the identity has a live member");
    let refused = runtime
        .end_incarnation_for_successor_locked(
            &alice,
            &live,
            created::SuccessorCause::Respawn,
            "row",
        )
        .await;
    assert!(
        refused.is_err(),
        "the host's refused build refuses the step: {refused:?}"
    );
    assert!(
        lock(&core.successors).is_empty()
            && core
                .core
                .live_member(&alice)
                .expect("the double's member reads")
                .is_some(),
        "Core was asked for nothing, and the member is as it was"
    );

    // A bridge without the step.
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let live = runtime
        .core_live_member(&alice)
        .await
        .expect("Core's live member reads")
        .expect("the identity has a live member");

    let seated = runtime
        .end_incarnation_for_successor_locked(
            &alice,
            &live,
            created::SuccessorCause::Respawn,
            "row",
        )
        .await
        .expect("the incarnation ends")
        .successor_seated;

    assert!(
        !seated,
        "a bridge without the step: the caller's wake seats the identity"
    );
    assert!(
        core.core
            .live_member(&alice)
            .expect("the double's member reads")
            .is_none(),
        "the incarnation was retired"
    );
}

/// Each line this thread logs that a roster identity's member is retired
/// and then woken: its level, its message and its `cause` field.
#[derive(Clone, Default)]
struct RetiredForSuccessorLines(Arc<StdMutex<Vec<(tracing::Level, String, String)>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for RetiredForSuccessorLines {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        #[derive(Default)]
        struct Fields {
            message: String,
            cause: Option<String>,
        }
        impl tracing::field::Visit for Fields {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "cause" {
                    self.cause = Some(value.to_string());
                }
            }
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.message = format!("{value:?}");
                }
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        if fields
            .message
            .contains("no same-session successor serves the identity's member")
            && let Some(cause) = fields.cause
        {
            lock(&self.0).push((*event.metadata().level(), fields.message, cause));
        }
    }
}

/// What the step logs of a member it retires for a successor.
enum RetiredLine {
    /// A warning that a restart before the wake ends the mobs the session
    /// owns, with this cause.
    WarnsOfTheLoss(&'static str),
    /// A warning that says the loss is not established, with this cause.
    WarnsNotEstablished(&'static str),
    /// A debug line with this cause, and no warning.
    Debug(&'static str),
    /// Nothing: Core seated the successor.
    Nothing,
}

/// A roster identity's member that no one-step successor serves is retired
/// and then woken, and each such step logs one line that names its cause
/// and says no more about a restart before the wake than holds for it:
///
/// - a session the store keeps (a bridge that does not say its sessions
///   outlive their members, a bridge without the step, and a member Core's
///   step refuses as one it cannot serve; here, a session whose creation
///   record cannot be read): a warning that such a restart ends the mobs
///   the session owns;
/// - a member placed on another host: a warning that says whether it does
///   is not established;
/// - a session kept in memory only, and a member without a session: a
///   debug line, and no warning.
///
/// A served member's step logs none. This test runs on one thread, so a
/// thread-local subscriber sees every event.
#[tokio::test]
async fn a_roster_member_no_successor_serves_is_retired_with_a_warning_that_names_the_cause() {
    use tracing_subscriber::layer::SubscriberExt as _;

    const THE_LOSS: &str = "a restart in between ends the mobs the session owns. Do not stop \
                            this process before the identity has woken";
    const NOT_ESTABLISHED: &str = "whether a restart before the wake succeeds ends the mobs its \
                                   session owns is not established";
    const UNREADABLE: &str = "unsupported for runtime mode turn_driven: the creation the \
                              member's session recorded cannot be read";

    let lines = RetiredForSuccessorLines::default();
    let _anchor = crate::test_diagnostics::capture_anchor();
    let _logging =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let alice = identity("personal:alice");
    let keeps_sessions = || SeatCore {
        sessions_outlive_members: true,
        ..SeatCore::default()
    };
    // (Core, the identity's spec, whether Core binds its member to a
    // session, the line expected)
    for (core, spec, has_session, expected) in [
        (
            SeatCore::default(),
            spec(&alice),
            true,
            RetiredLine::WarnsOfTheLoss(
                "its session bridge does not say whether the session outlives its member",
            ),
        ),
        (
            keeps_sessions(),
            spec(&alice),
            true,
            RetiredLine::WarnsOfTheLoss(
                "this session bridge does not implement respawn_member_on_own_session",
            ),
        ),
        (
            SeatCore {
                successor_unsupported_for_mode: Some(UNREADABLE.to_string()),
                ..keeps_sessions()
            },
            spec(&alice),
            true,
            RetiredLine::WarnsOfTheLoss(UNREADABLE),
        ),
        (
            keeps_sessions(),
            placed(&alice),
            true,
            RetiredLine::WarnsNotEstablished("its member is placed on another host"),
        ),
        (
            SeatCore {
                sessions_in_memory: true,
                ..SeatCore::default()
            },
            spec(&alice),
            true,
            RetiredLine::Debug("its session is kept in memory only"),
        ),
        (
            keeps_sessions(),
            spec(&alice),
            false,
            RetiredLine::Debug("its member holds no session"),
        ),
        (
            SeatCore {
                one_step_successor: true,
                ..SeatCore::default()
            },
            spec(&alice),
            true,
            RetiredLine::Nothing,
        ),
    ] {
        lock(&lines.0).clear();
        let core = Arc::new(core);
        let runtime = runtime_over(None, &core);
        register_live(&runtime, &core.core, spec, 0, SessionId::new())
            .await
            .expect("registered live");
        let mut live = runtime
            .core_live_member(&alice)
            .await
            .expect("Core's live member reads")
            .expect("the identity has a live member");
        if !has_session {
            // A member Core binds to no session.
            live.session_id = None;
        }

        let seated = runtime
            .end_incarnation_for_successor_locked(
                &alice,
                &live,
                created::SuccessorCause::Respawn,
                "row",
            )
            .await
            .expect("the incarnation ends")
            .successor_seated;

        let logged = lock(&lines.0).clone();
        let (level, text, cause) = match expected {
            RetiredLine::WarnsOfTheLoss(cause) => (tracing::Level::WARN, Some(THE_LOSS), cause),
            RetiredLine::WarnsNotEstablished(cause) => {
                (tracing::Level::WARN, Some(NOT_ESTABLISHED), cause)
            }
            RetiredLine::Debug(cause) => (tracing::Level::DEBUG, None, cause),
            RetiredLine::Nothing => {
                assert!(seated, "Core seated the successor");
                assert!(
                    logged.is_empty(),
                    "a served member's step logs no such line: {logged:?}"
                );
                continue;
            }
        };
        assert!(!seated, "{cause}: Core seated no successor");
        assert!(
            core.core
                .live_member(&alice)
                .expect("the double's member reads")
                .is_none(),
            "{cause}: the member was retired"
        );
        let [(logged_level, logged_text, logged_cause)] = logged.as_slice() else {
            panic!("{cause}: one line: {logged:?}");
        };
        assert_eq!(
            *logged_level, level,
            "{cause}: the line's level: {logged:?}"
        );
        assert!(
            logged_cause.contains(cause),
            "the line names the cause '{cause}': {logged:?}"
        );
        assert!(
            text.is_none_or(|text| logged_text.contains(text)),
            "{cause}: the line says '{text:?}': {logged:?}"
        );
        for other in [THE_LOSS, NOT_ESTABLISHED] {
            assert!(
                text == Some(other) || !logged_text.contains(other),
                "{cause}: the line does not say '{other}': {logged:?}"
            );
        }
    }
}

/// A host customizer that counts the builds it is asked for.
#[derive(Default)]
struct CountsBuilds(AtomicUsize);

#[async_trait::async_trait]
impl AgentCustomizer for CountsBuilds {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A respawn of a roster member whose seat the host composed and Core's
/// step then does not serve (a bridge without the step, and a member Core's
/// step refuses) asks the host's customizer as often as a respawn that
/// retires the member without composing first (a bridge that does not say
/// its sessions outlive their members: the retire and wake of 0.9.14): the
/// build composed for the step seats the identity again at the wake's
/// declaration, which asks for no second one.
#[tokio::test]
async fn a_respawn_whose_composed_seat_cores_step_does_not_serve_asks_the_customizer_no_more() {
    let alice = identity("personal:alice");
    let mut asked = Vec::new();
    for (case, sessions_outlive_members, unsupported_for_mode) in [
        ("retired without a composed seat", false, None),
        ("a bridge without the step", true, None),
        (
            "a member Core's step refuses",
            true,
            Some(
                "unsupported for runtime mode turn_driven: the creation the member's session \
                 recorded cannot be read",
            ),
        ),
    ] {
        let session = SessionId::new();
        let core = Arc::new(SeatCore {
            archived: vec![session.clone()],
            resumes_onto_session: true,
            sessions_outlive_members,
            successor_unsupported_for_mode: unsupported_for_mode.map(str::to_string),
            ..SeatCore::default()
        });
        let runtime = runtime_over(None, &core);
        let customizer = Arc::new(CountsBuilds::default());
        runtime
            .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
            .await;
        register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
            .await
            .expect("registered live");
        runtime
            .materialize(&alice)
            .await
            .expect("the member is built");
        let before = customizer.0.load(Ordering::SeqCst);

        let scope = runtime
            .respawn(&alice)
            .await
            .unwrap_or_else(|error| panic!("{case}: the respawn succeeds: {error}"))
            .expect("a session-backed member has a delivery scope");

        assert_eq!(
            (scope.session_id(), scope.generation()),
            (&session, meerkat_mob::Generation::new(1)),
            "{case}: the respawn keeps the session, at the next generation"
        );
        assert!(
            lock(&core.successors).is_empty(),
            "{case}: Core's step seated no successor"
        );
        asked.push((case, customizer.0.load(Ordering::SeqCst) - before));
    }
    let retired = asked[0].1;
    assert!(
        retired > 0,
        "a respawn that retires the member asks the customizer: {asked:?}"
    );
    assert!(
        asked.iter().all(|(_, count)| *count == retired),
        "a seat composed for a step Core does not serve is asked for once: {asked:?}"
    );
}

/// A delivery to an identity whose built member Core retired: the
/// declaration before its admission has Core revive the identity on its
/// archived session, and Core's dispatch builds the member for the delivery.
/// The member is built once, and nothing is released.
#[tokio::test]
async fn a_delivery_over_an_archived_session_builds_the_member_once() {
    let alice = identity("personal:alice");
    let (core, runtime, _session) = retired_on_archived_session(&alice).await;

    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the delivery goes through");

    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "Meta resumes nothing: Core's declaration revives the identity"
    );
    assert!(lock(&core.releases).is_empty(), "nothing is released");
    assert_eq!(
        lock(&core.delivered).as_slice(),
        [AgentRuntimeId::parse("rt:personal:alice:1").expect("a runtime id")],
        "the delivery goes to the revived member"
    );
    assert_eq!(
        core.builds.load(Ordering::SeqCst),
        1,
        "the member is built once, for the delivery"
    );
}

/// The roster pass's declaration of an identity whose built member Core
/// retired has Core revive it on its archived session, Dormant: the pass
/// makes nothing live, so the identity is a Dormant member on its own
/// session, built at its first delivery.
#[tokio::test]
async fn the_roster_pass_revives_an_archived_session_dormant() {
    let alice = identity("personal:alice");
    let (core, runtime, session) = retired_on_archived_session(&alice).await;

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;

    let (_, binding) = pass_binding(&outcomes[&alice])
        .unwrap_or_else(|| panic!("alice is seated: {:?}", outcomes[&alice]));
    assert_eq!(
        binding.session_id,
        Some(session),
        "seated on its own session"
    );
    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "Meta resumes nothing: Core's declaration revives the identity"
    );
    assert!(
        lock(&core.materialized).is_empty(),
        "the member is not materialized after the pass"
    );
    assert_eq!(core.builds.load(Ordering::SeqCst), 0, "nothing is built");
    assert_eq!(
        core.wakes.load(Ordering::SeqCst),
        0,
        "the pass wakes nothing"
    );
}

/// A declared role migration is the identity's declaration's: the
/// registration that declares the new role has Core release the member and
/// then seat its successor on its own session under that role, Dormant, so
/// the registration builds nothing; the materialization after it has Core's
/// wake build the member under the new role, once.
#[tokio::test]
async fn a_declared_migration_then_a_materialization_builds_the_member_once() {
    let alice = identity("personal:alice");
    let previous = meerkat_mob::ProfileName::from("previous");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        resumes_onto_session: true,
        migrations: BTreeMap::from([(alice.clone(), previous.clone())]),
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    // Core holds alice on her session under her previous role; the roster
    // names her new one.
    bind_live(&core.core, &alice, &previous, 0, Some(session.clone())).expect("Core holds alice");
    runtime
        .register(spec(&alice))
        .await
        .expect("the identity registers");
    assert_eq!(core.restamps.load(Ordering::SeqCst), 1, "one restamp");
    assert_eq!(
        core.resumes.load(Ordering::SeqCst),
        0,
        "Meta resumes nothing: Core's declaration restamps the member"
    );
    assert_eq!(
        lock(&core.releases).as_slice(),
        std::slice::from_ref(&alice),
        "the declaration releases the member before its restamp"
    );
    assert_eq!(
        core.builds.load(Ordering::SeqCst),
        0,
        "the registration builds nothing: the successor is seated Dormant"
    );
    assert!(
        lock(&core.materialized).is_empty(),
        "nothing is materialized before the wake"
    );

    let scope = runtime
        .materialize(&alice)
        .await
        .expect("the materialization succeeds")
        .expect("a session-backed member has a delivery scope");

    assert_eq!(scope.session_id(), &session, "the member keeps its session");
    assert_eq!(
        core.core
            .last_member_binding(&alice)
            .expect("Core's history reads")
            .map(|binding| binding.role().clone()),
        Some(meerkat_mob::ProfileName::from("personal")),
        "the member runs the new role"
    );
    assert_eq!(
        core.restamps.load(Ordering::SeqCst),
        1,
        "the materialization restamps nothing again"
    );
    assert_eq!(
        core.builds.load(Ordering::SeqCst),
        1,
        "the materialization's wake builds the member once"
    );
}

/// A declared role migration of an identity whose first-boot row Core
/// already shows done: the pass declares the row's `Resume` request again
/// with the migration, and Core carries the request out (it ends the host
/// preparation Meta asked for at start, which would refuse the restamp's
/// retirement of the member under its previous role), releases the member
/// and seats its successor on its own session under the new role, Dormant.
/// The identity's next delivery goes through.
#[tokio::test]
async fn a_declared_migration_over_a_done_first_boot_row_ends_its_host_preparation() {
    let alice = identity("personal:alice");
    let previous = meerkat_mob::ProfileName::from("previous");
    let session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: alice.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore {
        resumes_onto_session: true,
        admits_deliveries: true,
        migrations: BTreeMap::from([(alice.clone(), previous.clone())]),
        ..SeatCore::default()
    });
    // Core holds alice on the row's session under her previous role: the
    // row is done.
    bind_live(&core.core, &alice, &previous, 0, Some(session.clone())).expect("Core holds alice");
    lock(&core.host_pending).insert(alice.clone());
    let runtime = runtime_over(Some(state_dir.path()), &core);

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;

    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert_eq!(
        core.session_of(&alice),
        Some(session.clone()),
        "the migration keeps the identity's session"
    );
    assert_eq!(
        core.core
            .last_member_binding(&alice)
            .expect("Core's history reads")
            .map(|binding| binding.role().clone()),
        Some(meerkat_mob::ProfileName::from("personal")),
        "the member runs the new role"
    );
    assert!(
        !lock(&core.host_pending).contains(&alice),
        "the declaration ended the host preparation Meta asked for"
    );
    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the identity's next delivery goes through");
}

/// A reset Core refuses before any of it starts (here: the mob is not
/// running) answers the typed retryable refusal; Core's journal holds no
/// fact of it, so it takes its rotation record back, and no later roster
/// compile or restart resets the identity. A record an earlier reset left
/// is put back as it was.
#[tokio::test]
async fn a_reset_core_refuses_before_it_starts_leaves_no_rotation_to_carry_out() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore {
        refuses_rotation: true,
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    for who in [&alice, &bob] {
        register_live(&runtime, &core.core, spec(who), 0, SessionId::new())
            .await
            .expect("registered live");
    }
    // An earlier reset of bob left its record.
    seed_rotation_record(&runtime, &bob, "reset", Some(0)).await;
    let earlier = rotation_records(&runtime)
        .await
        .remove(&bob)
        .expect("bob's earlier record");

    for who in [&alice, &bob] {
        let refused = runtime.reset(who).await;
        assert!(
            matches!(
                refused,
                Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
            ),
            "{who}: {refused:?}"
        );
    }

    let records = rotation_records(&runtime).await;
    assert!(
        !records.contains_key(&alice),
        "the refused reset left no record: {records:?}"
    );
    assert_eq!(
        records.get(&bob),
        Some(&earlier),
        "bob's earlier record is put back as it was"
    );
    // The next compile resets nobody: alice stays as she was.
    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert!(
        lock(&core.rotations).is_empty(),
        "Core was asked to rotate nobody"
    );
    assert_eq!(
        core.generation_of(&alice),
        Some(0),
        "alice keeps her generation"
    );
}

/// The rotation records the runtime's record store holds now, by identity:
/// the mirror a rollback to 0.9.10 reads, read here as that rollback reads
/// it (the runtime never reads it).
async fn rotation_records(
    runtime: &IdentityRuntime,
) -> BTreeMap<AgentIdentity, crate::runtime::IdentityRotationIntent> {
    let (store, mob_id) = runtime.identity_record_store();
    store
        .load_identity_rotation_intents(&mob_id)
        .await
        .expect("the records read")
        .into_iter()
        .map(|record| (identity(&record.identity), record))
        .collect()
}

/// Write `who`'s rotation record into the runtime's record store, as an
/// earlier call (or an earlier Meta) left it.
async fn seed_rotation_record(
    runtime: &IdentityRuntime,
    who: &AgentIdentity,
    verb: &str,
    from_generation: Option<u64>,
) {
    let (store, mob_id) = runtime.identity_record_store();
    store
        .set_identity_rotation_intent(&crate::runtime::IdentityRotationIntent {
            mob_id,
            identity: who.as_str().to_string(),
            verb: verb.to_string(),
            from_generation,
            recorded_at_ms: 1,
        })
        .await
        .expect("the record is written");
}

/// A record store whose rotation records do not read; everything else is an
/// in-memory store's.
#[derive(Default)]
struct RotationReadsFail {
    inner: crate::runtime::InMemoryMetadataStore,
}

#[async_trait::async_trait]
impl crate::runtime::PersistentMetadataStore for RotationReadsFail {
    async fn get_subscription_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<u64>, crate::runtime::MetadataStoreError> {
        self.inner.get_subscription_cursor(mob_id).await
    }

    async fn set_subscription_cursor(
        &self,
        mob_id: &str,
        cursor: u64,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.set_subscription_cursor(mob_id, cursor).await
    }

    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<Option<crate::runtime::IdentityToolRecord>, crate::runtime::MetadataStoreError>
    {
        self.inner.identity_tool_record(mob_id, identity).await
    }

    async fn set_identity_tool_record(
        &self,
        record: &crate::runtime::IdentityToolRecord,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.set_identity_tool_record(record).await
    }

    async fn load_identity_rotation_intents(
        &self,
        _mob_id: &str,
    ) -> Result<Vec<crate::runtime::IdentityRotationIntent>, crate::runtime::MetadataStoreError>
    {
        Err(crate::runtime::MetadataStoreError::Io(
            "the rotation records do not read".to_string(),
        ))
    }

    async fn set_identity_rotation_intent(
        &self,
        intent: &crate::runtime::IdentityRotationIntent,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.set_identity_rotation_intent(intent).await
    }

    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner
            .clear_identity_rotation_intent(mob_id, identity)
            .await
    }

    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<crate::runtime::LifecycleProjectionCursor>, crate::runtime::MetadataStoreError>
    {
        self.inner.lifecycle_projection_cursor(mob_id).await
    }

    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &crate::runtime::LifecycleProjectionCursor,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.set_lifecycle_projection_cursor(cursor).await
    }

    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::runtime::LifecycleIntentKey,
    ) -> Result<Option<crate::runtime::LifecycleEffectIntent>, crate::runtime::MetadataStoreError>
    {
        self.inner.lifecycle_effect_intent(mob_id, key).await
    }

    async fn set_lifecycle_effect_intent(
        &self,
        intent: &crate::runtime::LifecycleEffectIntent,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.set_lifecycle_effect_intent(intent).await
    }

    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::runtime::LifecycleIntentKey,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.clear_lifecycle_effect_intent(mob_id, key).await
    }

    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<crate::runtime::LifecycleEffectIntent>, crate::runtime::MetadataStoreError>
    {
        self.inner.lifecycle_effect_intents(mob_id).await
    }

    async fn record_lifecycle_effect_failure(
        &self,
        failure: &crate::runtime::LifecycleEffectFailure,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        self.inner.record_lifecycle_effect_failure(failure).await
    }

    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<crate::runtime::LifecycleEffectFailure>, crate::runtime::MetadataStoreError>
    {
        self.inner
            .lifecycle_effect_failures(mob_id, skip, limit)
            .await
    }

    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> Result<usize, crate::runtime::MetadataStoreError> {
        self.inner
            .prune_lifecycle_effect_failures(mob_id, keep)
            .await
    }

    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> Result<crate::runtime::MobRecordsRelease, crate::runtime::MetadataStoreError> {
        self.inner.release_mob_records(mob_id).await
    }
}

/// A reset over a record store whose rotation records do not read starts
/// and finishes its rotation: the records are a mirror written for a
/// rollback to 0.9.10, which the verb writes after Core's answer and never
/// reads. The mirror then holds what 0.9.10 leaves at rest after a
/// rotation: no record.
///
/// RED before the verbs stopped reading the records: the reset was refused,
/// retryable, because they could not be read.
#[tokio::test]
async fn rotation_survives_an_unreadable_meta_record_store() {
    use crate::runtime::PersistentMetadataStore as _;

    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let records = Arc::new(RotationReadsFail::default());
    runtime.set_identity_records(records.clone(), "unreadable".to_string());
    let session = SessionId::new();
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");

    let fresh = runtime
        .reset(&alice)
        .await
        .expect("the reset starts and finishes its rotation");

    assert_ne!(
        fresh.session_id(),
        Some(&session),
        "the reset gives alice a fresh session"
    );
    assert_eq!(
        lock(&core.rotations).clone(),
        vec![alice.clone()],
        "Core rotated alice once"
    );
    assert!(
        records
            .inner
            .load_identity_rotation_intents("unreadable")
            .await
            .expect("the inner records read")
            .is_empty(),
        "the mirror holds no record after the rotation"
    );
}

/// The rotation mirror after a rotation holds no record for the identity,
/// an earlier call's included: 0.9.10 writes its record over the earlier one
/// and removes it once Core answers, so that is what a rollback finds.
#[tokio::test]
async fn the_rotation_mirror_after_a_rotation_holds_no_record() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    // An earlier reset of alice left its record.
    seed_rotation_record(&runtime, &alice, "reset", Some(0)).await;

    runtime
        .reset(&alice)
        .await
        .expect("the reset rotates alice");

    assert!(
        rotation_records(&runtime).await.is_empty(),
        "the rotation left no record, and took the earlier one with it"
    );
}

/// The rotation mirror after a delete whose rotation may have started names
/// that rotation as 0.9.10 leaves it at rest (its verb and the generation it
/// rotates from), so a rollback drives it to its end.
#[tokio::test]
async fn the_rotation_mirror_after_a_delete_that_may_have_started_names_it() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    *lock(&core.rotation_failure) = Some(BridgeError::Mob(
        "the retirement ran past its bound".to_string(),
    ));
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");

    let failed = runtime.delete_identity(&alice).await;
    let Err(IdentityRuntimeError::Internal(detail)) = &failed else {
        panic!("the delete answers that its rotation may have started: {failed:?}");
    };
    assert!(detail.contains("may have started"), "{detail}");
    let kept = rotation_records(&runtime).await.remove(&alice);
    assert_eq!(
        kept.as_ref()
            .map(|record| (record.verb.as_str(), record.from_generation)),
        Some(("delete_identity", Some(0))),
        "{kept:?}"
    );
}

/// Every production source of this crate: each `.rs` file under `src/` (its
/// binaries included), by its path from `src/`, except the test files
/// (`*_tests.rs`, `tests.rs`, and the files of a `tests` or `*_tests`
/// directory). A guard that reads these reads a file added later too.
fn crate_production_sources() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("the crate's sources list") {
            let path = entry.expect("a source entry reads").path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            if path.is_dir() {
                if name != "tests" && !name.ends_with("_tests") {
                    dirs.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("a source reads");
            let relative = path
                .strip_prefix(&root)
                .expect("a source under src")
                .to_string_lossy()
                .replace('\\', "/");
            sources.push((relative, source));
        }
    }
    sources.sort();
    sources
}

/// Source guard: nothing in the crate reads the rotation records. They are
/// a mirror written for a rollback to 0.9.10, whose roster pass drives the
/// rotation a record names to its end, kept only while that rollback is
/// supported (until 0.9.12): a verb writes its record after Core's answer
/// and reads none, and nothing else reads them online. Every production
/// source is read ([`crate_production_sources`]), a file added later
/// included: a store that implements the read defines it and calls it
/// nowhere.
///
/// RED before the verbs stopped reading the records: the reset and delete
/// verbs read them to put an earlier call's record back after a refusal. A
/// reader planted in a new file fails it too.
#[test]
fn the_identity_runtime_never_reads_its_rotation_records() {
    let sources = crate_production_sources();
    assert!(
        sources
            .iter()
            .any(|(file, _)| file == "identity_first/runtime.rs"),
        "the crate's sources were read"
    );
    for (file, source) in &sources {
        let production = production_code(source);
        let named = production
            .matches("load_identity_rotation_intents(")
            .count();
        let defined = production
            .matches("fn load_identity_rotation_intents(")
            .count();
        assert_eq!(
            named - defined,
            0,
            "{file} reads `load_identity_rotation_intents`: the rotation records are a \
             rollback's mirror, written and never read"
        );
        assert!(
            !production.contains("pending_rotation_intents"),
            "{file} names `pending_rotation_intents`: the rotation records are a rollback's \
             mirror, written and never read"
        );
    }
}

/// A reset of an identity its host holds in this process (a held pass's
/// roster or a held add marked it) and that Core never created asks Core's
/// verdict first, by the identity's declaration: Core answers that it
/// awaits its held creation, so the reset answers `HeldCompletionOwed` and
/// asks Core for no fresh life.
///
/// RED before the host's hold was the declaration's held flag: with no
/// state directory the mark was kept nowhere, so the reset gave the identity
/// a fresh life outside its host's held protocol.
#[tokio::test]
async fn a_reset_of_an_identity_its_host_holds_answers_core_s_held_creation_verdict() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    // The host holds alice before her registration declares her, as a
    // held pass's roster or a held add holds an identity first.
    runtime
        .mark_held_completion_owed(std::slice::from_ref(&alice))
        .await
        .expect("the host holds alice");
    register_all(&runtime, &[spec(&alice)]).await;
    let applied = core.apply_calls.load(Ordering::SeqCst);

    let refused = runtime.reset(&alice).await;

    assert!(
        matches!(
            &refused,
            Err(IdentityRuntimeError::HeldCompletionOwed { identity }) if *identity == alice
        ),
        "{refused:?}"
    );
    assert!(
        core.apply_calls.load(Ordering::SeqCst) > applied,
        "the reset asked Core's verdict by the identity's declaration"
    );
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        0,
        "Core was asked for no fresh life"
    );
    assert!(
        core.session_of(&alice).is_none(),
        "Core holds no member of alice"
    );
}

/// Held creation follows the host's hold in each process, in every
/// composition (a state directory, or none): the marks a held pass writes
/// are the mirror for a rollback to 0.9.10, never read here. After a restart
/// over the same Core, an identity a held pass never published awaits its
/// held creation when the restarted host holds it again, and is seated as
/// any other identity when it does not; Core never created it, so Core's
/// verdict decides either way. (The host store composition is
/// `a_failover_build_never_reads_the_held_completion_marks_the_realm_keeps`.)
///
/// RED before the marks stopped being read: without a state directory the
/// restarted host's hold reached no declaration (the identity was seated
/// outside its held protocol), and with one the marks refused an identity
/// its host no longer held.
#[tokio::test]
async fn held_creation_follows_the_host_s_hold_across_a_restart_in_every_composition() {
    for durable in [false, true] {
        let alice = identity("personal:alice");
        let core = Arc::new(SeatCore::default());
        let state_dir = tempfile::tempdir().expect("state dir");
        let compose = |core: &Arc<SeatCore>| {
            let runtime = runtime_over(None, core);
            runtime.set_held_completion_state_dir(durable.then(|| state_dir.path().to_path_buf()));
            runtime
        };
        // The first process: a held pass marks alice before it declares
        // her, and never publishes her.
        {
            let runtime = compose(&core);
            runtime
                .mark_held_completion_owed(std::slice::from_ref(&alice))
                .await
                .expect("the host holds alice");
            register_all(&runtime, &[spec(&alice)]).await;
        }
        // A restart whose host holds alice again: she awaits her held
        // creation, and a door is refused typed.
        {
            let runtime = compose(&core);
            runtime
                .mark_held_completion_owed(std::slice::from_ref(&alice))
                .await
                .expect("the host holds alice again");
            register_all(&runtime, &[spec(&alice)]).await;
            let refused = runtime.materialize(&alice).await;
            assert!(
                matches!(
                    &refused,
                    Err(IdentityRuntimeError::HeldCompletionOwed { .. })
                ),
                "durable={durable}: {refused:?}"
            );
            assert!(
                core.session_of(&alice).is_none(),
                "durable={durable}: Core seated nothing"
            );
        }
        // A restart whose host does not hold alice: she is seated as any
        // other identity.
        {
            let runtime = compose(&core);
            let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
            assert!(
                pass_refusal(&outcomes[&alice]).is_none(),
                "durable={durable}: {:?}",
                outcomes[&alice]
            );
            assert!(
                core.session_of(&alice).is_some(),
                "durable={durable}: Core seated alice"
            );
        }
    }
}

/// Source guard: nothing online reads the held-completion marks. They are
/// the mirror written for a rollback to 0.9.10, whose runtime reads them back
/// after a restart, kept only while that rollback is supported (until
/// 0.9.12); held creation follows the host's hold in this process and Core's
/// verdict. Two offline diagnostics read them until the mirror expires, each
/// in one function: the gateway's identity census (`held_completion_owed`)
/// and the offline `identity-reset`, which refuses on a mark and never acts
/// on it. Every production source is read ([`crate_production_sources`]), a
/// file added later included: the marks' own module defines the readers and
/// calls them nowhere.
///
/// RED before the marks stopped being read: the identity runtime read them
/// before a declaration, a held create and a fresh life. A reader planted in
/// a new file fails it too.
#[test]
fn nothing_online_reads_the_held_completion_marks() {
    const READERS: [&str; 4] = [
        "load_held_completion_marks",
        "read_host_store_marks",
        "read_host_store_rollback_marks",
        "read_rollback_marks",
    ];
    const OFFLINE: [(&str, &str); 2] = [
        (
            "storage_migrate_native/offline_identities.rs",
            "fn identity_census_offline(",
        ),
        ("storage_migrate_native/identity_reset.rs", "fn reset("),
    ];
    let sources = crate_production_sources();
    for (offline, _) in OFFLINE {
        assert!(
            sources.iter().any(|(file, _)| file == offline),
            "{offline} was read"
        );
    }
    for (file, source) in &sources {
        let production = production_code(source);
        let offline = OFFLINE
            .iter()
            .find(|(offline, _)| offline == file)
            .map(|(_, function)| *function);
        for reader in READERS {
            if offline.is_some() && reader == "read_rollback_marks" {
                continue;
            }
            let named = production.matches(&format!("{reader}(")).count();
            let defined = production.matches(&format!("fn {reader}(")).count();
            assert_eq!(
                named - defined,
                0,
                "{file} reads the held-completion marks (`{reader}`): they are a rollback's \
                 mirror, written and never read"
            );
        }
        let Some(function) = offline else {
            continue;
        };
        let body = item_body(&production, function);
        let everywhere = production.matches("read_rollback_marks(").count();
        assert!(
            body.contains("read_rollback_marks("),
            "{file}: `{function}` reads the rollback mirror as its offline diagnostic"
        );
        assert_eq!(
            body.matches("read_rollback_marks(").count(),
            everywhere,
            "{file} reads the held-completion marks outside `{function}`"
        );
    }
}

/// A roster pass that moves a seated identity to another profile keeps it a
/// member: with no migration declared, Core holds it typed under its
/// previous role and releases its live member, never retiring it. Its
/// deliveries are refused typed and Core's binding stays as it was.
#[tokio::test]
async fn a_reprofiled_identity_without_a_declared_migration_stays_seated_and_held() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let mut registered = spec(&alice);
    registered.profile = meerkat_mob::ProfileName::from("previous");
    register_live(&runtime, &core.core, registered, 0, session.clone())
        .await
        .expect("registered live");

    let outcome = roster_pass(&runtime, &[spec(&alice)], None)
        .await
        .remove(&alice)
        .expect("the pass answers alice");
    assert!(
        matches!(
            pass_refusal(&outcome),
            Some(IdentityRuntimeError::WakeHeld {
                hold: WakeHold::RoleMigrationNotApplied,
                ..
            })
        ),
        "{outcome:?}"
    );
    assert_eq!(
        lock(&core.releases).as_slice(),
        std::slice::from_ref(&alice),
        "the live member is released"
    );
    assert_eq!(
        core.generation_of(&alice),
        Some(0),
        "never retired: the binding keeps its generation"
    );
    let refused = runtime.send(&alice, &text("hello")).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::WakeHeld {
                hold: WakeHold::RoleMigrationNotApplied,
                ..
            })
        ),
        "{refused:?}"
    );
    assert!(
        lock(&core.delivered).is_empty(),
        "nothing is delivered under the previous role"
    );
    assert_eq!(
        core.session_of(&alice),
        Some(session),
        "the identity keeps its session"
    );
}

/// The same move with the migration declared: Core releases the member and
/// seats its successor on its own session under the new role, Dormant, and
/// its next delivery goes through.
#[tokio::test]
async fn a_reprofiled_identity_with_a_declared_migration_moves_onto_its_own_session() {
    let alice = identity("personal:alice");
    let previous = meerkat_mob::ProfileName::from("previous");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        resumes_onto_session: true,
        admits_deliveries: true,
        migrations: BTreeMap::from([(alice.clone(), previous.clone())]),
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let mut registered = spec(&alice);
    registered.profile = previous;
    register_live(&runtime, &core.core, registered, 0, session.clone())
        .await
        .expect("registered live");

    let outcome = roster_pass(&runtime, &[spec(&alice)], None)
        .await
        .remove(&alice)
        .expect("the pass answers alice");

    assert!(pass_refusal(&outcome).is_none(), "{outcome:?}");
    assert_eq!(
        core.session_of(&alice),
        Some(session),
        "the member keeps its session"
    );
    assert_eq!(
        core.core
            .last_member_binding(&alice)
            .expect("Core's history reads")
            .map(|binding| binding.role().clone()),
        Some(meerkat_mob::ProfileName::from("personal")),
        "the member runs the new role"
    );
    assert!(
        lock(&core.materialized).is_empty(),
        "the restamp seats the successor Dormant: the member is not materialized after the pass"
    );
    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the moved identity's delivery goes through");
}

#[tokio::test]
async fn delete_ends_old_subscriptions_and_keeps_the_fresh_life_subscribable() {
    use tokio::sync::broadcast::error::TryRecvError;

    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let mut old = runtime.subscribe(&alice).await.unwrap();

    runtime.delete_identity(&alice).await.unwrap().unwrap();
    assert!(matches!(old.try_recv(), Err(TryRecvError::Closed)));
    let mut fresh = runtime.subscribe(&alice).await.expect("still registered");
    assert!(matches!(fresh.try_recv(), Err(TryRecvError::Empty)));
    runtime.reset(&alice).await.unwrap();
    assert!(matches!(
        fresh.try_recv(),
        Ok(IdentityEvent::StateChanged {
            identity,
            new_state: IdentityLifecycleState::Active,
        }) if identity == alice
    ));
}

#[tokio::test]
async fn roster_replacement_publishes_the_note_and_row_index_in_one_write() {
    use crate::identity_first::types::{
        DeliveryErrorClass, DeliveryErrorRecord, ReloadAttemptOutcome, ReloadAttemptRecord,
        WakeRefusal, WakeRefusalRemedy,
    };

    let runtime = runtime_over(None, &Arc::new(SeatCore::default()));
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    runtime.register_created_locked(spec(&bob)).await;
    // The first roster insertion leaves the existing row alone. Adoption
    // then puts both profiles in the index before the roster takes Alice back.
    runtime.register_locked(spec(&alice)).await;
    assert!(runtime.row_profiles_in_step().await);
    runtime.register_created_locked(spec(&alice)).await;
    assert!(runtime.row_profiles_in_step().await);
    let mut events = runtime.subscribe(&alice).await.unwrap();
    let refusal = WakeRefusal {
        code: -1,
        session_id: SessionId::new(),
        remedy: WakeRefusalRemedy::OperatorReview,
    };
    {
        let mut entries = runtime.entries.write().await;
        let previous = entries.get_mut(&alice).unwrap();
        previous.wake_refusal = Some(refusal.clone());
        assert!(previous.roster_listing_superseded);
        previous.last_delivery_error = Some(DeliveryErrorRecord {
            class: DeliveryErrorClass::AdmissionTimeout,
            detail: String::new(),
            data: None,
            at_unix_ms: 1,
        });
        previous.last_reload = Some(ReloadAttemptRecord {
            outcome: ReloadAttemptOutcome::Failed,
            detail: None,
            data: None,
            at_unix_ms: 2,
        });
    }
    let mut updates = runtime.entries.subscribe();
    for (note, expected) in [(Some(true), true), (None, true), (Some(false), false)] {
        let mut next = spec(&alice);
        next.profile = meerkat_mob::ProfileName::from("reviewer");
        // Hold the next lock to inspect the transaction immediately on publication.
        let channels = runtime.event_channels.read().await;
        let write = runtime.register_locked_noting(next.clone(), note);
        tokio::pin!(write);
        tokio::select! {
            changed = updates.changed() => changed.unwrap(),
            () = &mut write => panic!("registration skipped the event channel lock"),
        }
        assert!(runtime.row_profiles_in_step().await);
        assert!(runtime.entries.row_profiles().contains_key(&bob));
        {
            let entries = runtime.entries.read().await;
            let entry = &entries[&alice];
            assert_eq!(entry.spec, next);
            assert_eq!(
                entry.bootstrap_generation,
                runtime.current_bootstrap_generation()
            );
            assert_eq!(entry.declaration_refused, expected);
            assert_eq!(entry.wake_refusal.as_ref(), Some(&refusal));
            assert!(!entry.created && !entry.roster_listing_superseded);
            assert!(entry.last_delivery_error.is_none() && entry.last_reload.is_none());
        }
        drop(channels);
        write.await;
        assert!(!updates.has_changed().unwrap());
    }
    runtime
        .emit_event(
            &alice,
            IdentityEvent::StateChanged {
                identity: alice.clone(),
                new_state: IdentityLifecycleState::Active,
            },
        )
        .await;
    assert!(events.try_recv().is_ok());
}

#[tokio::test]
async fn identity_events_allocate_on_subscribe_and_end_on_removal() {
    use tokio::sync::broadcast::error::TryRecvError;

    let runtime = runtime_over(None, &Arc::new(SeatCore::default()));
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let event = || IdentityEvent::StateChanged {
        identity: alice.clone(),
        new_state: IdentityLifecycleState::Active,
    };
    runtime.register_locked(spec(&alice)).await;
    runtime.register_created_locked(spec(&bob)).await;
    runtime.emit_event(&alice, event()).await;
    assert!(
        runtime
            .event_channels
            .read()
            .await
            .values()
            .all(|channel| channel.get().is_none())
    );

    let mut first = runtime.subscribe(&alice).await.unwrap();
    assert!(matches!(first.try_recv(), Err(TryRecvError::Empty)));
    runtime.register_created_locked(spec(&alice)).await;
    runtime.register_locked(spec(&alice)).await;
    let mut second = runtime.subscribe(&alice).await.unwrap();
    runtime.emit_event(&alice, event()).await;
    for receiver in [&mut first, &mut second] {
        assert!(matches!(
            receiver.try_recv(),
            Ok(IdentityEvent::StateChanged { identity, .. }) if identity == alice
        ));
    }
    assert!(runtime.event_channels.read().await[&bob].get().is_none());

    runtime.remove_unrecorded_for_test(&alice).await.unwrap();
    runtime.register_locked(spec(&alice)).await;
    let mut next = runtime.subscribe(&alice).await.unwrap();
    runtime.emit_event(&alice, event()).await;
    assert!(next.try_recv().is_ok());
    assert!(matches!(first.try_recv(), Err(TryRecvError::Closed)));
    assert!(matches!(second.try_recv(), Err(TryRecvError::Closed)));
}

#[tokio::test]
async fn restore_progress_keeps_each_watch_snapshot_counted_and_waits_for_the_pass() {
    use IdentityRestoreProgress::{Minted, Refused, Registered, Resumed, Resuming};

    let runtime = runtime_over(None, &Arc::new(SeatCore::default()));
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let mode = IdentityBootstrapMode::EagerMaterialize;
    let generation = runtime.begin_identity_bootstrap_pending(mode.clone());
    runtime
        .begin_identity_bootstrap(generation, mode, &[spec(&alice), spec(&bob)])
        .await;
    runtime.register_locked(spec(&alice)).await;
    runtime.register_created_locked(spec(&bob)).await;
    for member in [&alice, &bob] {
        assert_eq!(
            runtime
                .entries
                .read()
                .await
                .get(member)
                .expect("registered")
                .bootstrap_generation,
            generation
        );
    }

    let mut watch = runtime.watch_identity_bootstrap_status();
    let wait = runtime.wait_identity_bootstrap_terminal_with_generation(Duration::from_secs(10));
    tokio::pin!(wait);
    assert!(futures::poll!(&mut wait).is_pending());
    for (member, progress) in [
        (&alice, Registered),
        (&alice, Resuming),
        (&alice, Minted),
        (&alice, Resumed),
        (
            &bob,
            Refused {
                code: -1,
                kind: None,
            },
        ),
    ] {
        runtime.publish_restore_progress(member, progress.clone(), None);
        assert!(watch.has_changed().expect("watch open"));
        let snapshot = watch.borrow_and_update().clone();
        assert_eq!(
            snapshot.identities[member].restore.as_ref(),
            Some(&progress)
        );
        let mut recounted = snapshot.clone();
        recounted.refresh_aggregates();
        assert_eq!(snapshot, recounted);
        assert!(!snapshot.ready);
        assert!(futures::poll!(&mut wait).is_pending());
    }
    // Both members are terminal, but this pass is still open.
    assert!(watch.borrow().materialization_terminal());
    runtime.modify_bootstrap_status(Some(generation), |snapshot| {
        snapshot.complete = true;
        snapshot.refresh_aggregates();
    });
    let (settled, timed_out, observed_generation) = wait.await;
    assert!(!timed_out);
    assert_eq!(observed_generation, generation);
    assert_eq!(
        (settled.counts.active, settled.counts.broken, settled.ready),
        (1, 1, false)
    );

    runtime.publish_restore_progress(&bob, Resumed, None);
    assert!(watch.borrow().ready);
    runtime.mark_bootstrap_materialization_cancelled(&alice, Some(generation));
    assert_eq!(watch.borrow().counts.dormant, 1);
    assert!(!watch.borrow().ready);
}

/// The bootstrap pass's snapshot of one seated identity, `Active` and
/// ready, bound to the runtime's identity entry.
async fn ready_bootstrap_entry(runtime: &IdentityRuntime, identity: &AgentIdentity) {
    let generation =
        runtime.begin_identity_bootstrap_pending(super::IdentityBootstrapMode::EagerMaterialize);
    {
        let mut entries = runtime.entries.write().await;
        let entry = entries
            .get_mut(identity)
            .expect("the entry is bound to the pass");
        entry.spec = spec(identity);
        entry.bootstrap_generation = generation;
    }
    runtime.modify_bootstrap_status(Some(generation), |snapshot| {
        snapshot.identities.insert(
            identity.clone(),
            super::IdentityBootstrapEntry {
                state: super::IdentityBootstrapState::Active,
                error: None,
                restore: None,
            },
        );
        snapshot.complete = true;
        snapshot.refresh_aggregates();
    });
}

/// A door's wake Core refuses for the build preparation the member's host
/// asked to retry (`BuildPreparationRetry`) retries that preparation
/// (`resolve_member_build_preparation`) and wakes the member again, once:
/// the member is materialized on the retry.
///
/// RED before the door answered Core's typed refusal: the materialization
/// was refused retryable, and Core was asked for no retry.
#[tokio::test]
async fn a_door_wake_refused_for_a_build_preparation_retry_retries_it_once() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    lock(&core.build_preparation_retry).insert(alice.clone());
    let wakes = core.wakes.load(Ordering::SeqCst);

    let woken = runtime.materialize(&alice).await;

    assert!(
        woken.is_ok(),
        "the retried wake materializes alice: {woken:?}"
    );
    assert_eq!(
        *lock(&core.resolves),
        vec![member_id(&alice).to_string()],
        "the door retried the build preparation once"
    );
    assert_eq!(
        core.wakes.load(Ordering::SeqCst) - wakes,
        2,
        "the refused wake and its one retry"
    );
}

/// A send whose delivery Core refuses for the build preparation the
/// member's host asked to retry retries that preparation and delivers once:
/// the door's one retry covers a delivery's wake as it covers its own.
///
/// RED before the door answered Core's typed refusal: the send was refused
/// retryable, and nothing was delivered.
#[tokio::test]
async fn a_send_refused_for_a_build_preparation_retry_is_delivered_after_one_retry() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    lock(&core.build_preparation_retry).insert(alice.clone());

    let sent = runtime.send(&alice, &text("hello")).await;

    assert!(sent.is_ok(), "the retried delivery goes through: {sent:?}");
    assert_eq!(
        *lock(&core.resolves),
        vec![member_id(&alice).to_string()],
        "the door retried the build preparation once"
    );
    assert_eq!(lock(&core.delivered).len(), 1, "delivered once");
}

/// A healthy door wake asks Core for nothing extra: no build preparation
/// retry, one wake.
#[tokio::test]
async fn a_healthy_door_wake_retries_no_build_preparation() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let wakes = core.wakes.load(Ordering::SeqCst);

    let woken = runtime.materialize(&alice).await;

    assert!(woken.is_ok(), "{woken:?}");
    assert!(lock(&core.resolves).is_empty(), "no retry was asked");
    assert_eq!(core.wakes.load(Ordering::SeqCst) - wakes, 1);
}

/// A door's retried wake that Core refuses again for the build preparation
/// (the host's preparer refused the retry too) surfaces typed and
/// retryable: the door retries once, never in a loop.
///
/// RED before the door answered Core's typed refusal: the first refusal
/// surfaced, and Core was asked for no retry.
#[tokio::test]
async fn a_second_build_preparation_retry_refusal_surfaces_typed() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    lock(&core.preparation_refuses).insert(alice.clone());
    lock(&core.build_preparation_retry).insert(alice.clone());
    let wakes = core.wakes.load(Ordering::SeqCst);

    let refused = runtime.materialize(&alice).await;

    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(
        *lock(&core.resolves),
        vec![member_id(&alice).to_string()],
        "the door retried the build preparation once"
    );
    assert_eq!(
        core.wakes.load(Ordering::SeqCst) - wakes,
        2,
        "the refused wake and its one retry, never more"
    );
}

/// A governed input's binder no row reaches: the lane's steps before any
/// bind are what the rows read.
struct NeverBound;

#[async_trait::async_trait]
impl crate::identity_first::bridge::GovernedInputBinder for NeverBound {
    async fn try_bind(
        &self,
        _context: &crate::identity_first::bridge::GovernedBindContext,
        _input: meerkat_runtime::Input,
    ) -> Result<
        crate::identity_first::bridge::BoundGovernedInput,
        crate::identity_first::bridge::GovernedBindError,
    > {
        Err(crate::identity_first::bridge::GovernedBindRefusal::denied("never bound").into())
    }

    fn retain_unresolved(
        &self,
        _settlement: Box<dyn crate::identity_first::bridge::GovernedSettlement>,
        _detail: &str,
    ) {
    }
}

/// The seven places a door wakes or delivers a member, each of which
/// answers Core's refusal for the build preparation the member's host asked
/// to retry.
#[derive(Clone, Copy, Debug)]
enum DoorLane {
    Materialize,
    GovernedInput,
    SendIngress,
    SendTicketed,
    SendAwaitingCommit,
    DispatchTicketed,
    DispatchPlain,
}

/// The door's one build preparation retry, on every lane: a lane whose
/// first attempt Core refuses for the build preparation the member's host
/// asked to retry (`BuildPreparationRetry`) retries that preparation once
/// (`resolve_member_build_preparation`), which ends Core's cause, and
/// attempts once more, so Core sees the lane's attempt twice. The lanes:
/// the materialization, the governed input's wake before its bind, the
/// three send lanes (ingress, ticketed, awaiting commit) and the two
/// dispatch lanes (ticketed, plain).
///
/// Pin: a lane that took no door step surfaces Core's refusal with no retry
/// asked, and one that took the step and attempted no more answers the
/// refusal the step ended, after one attempt. Every lane is driven, and
/// every lane that does not retry is named.
#[tokio::test]
async fn every_door_lane_retries_a_build_preparation_once() {
    let mut not_retried = Vec::new();
    for lane in [
        DoorLane::Materialize,
        DoorLane::GovernedInput,
        DoorLane::SendIngress,
        DoorLane::SendTicketed,
        DoorLane::SendAwaitingCommit,
        DoorLane::DispatchTicketed,
        DoorLane::DispatchPlain,
    ] {
        let alice = identity("personal:alice");
        let core = Arc::new(SeatCore {
            admits_deliveries: true,
            tracks_turn_output: true,
            ..SeatCore::default()
        });
        let runtime = runtime_over(None, &core);
        register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        lock(&core.build_preparation_retry).insert(alice.clone());
        let attempted = lane_attempts(&core, lane);

        let answered = drive_door_lane(&runtime, &alice, lane).await;

        let attempts = lane_attempts(&core, lane) - attempted;
        let resolves = lock(&core.resolves).clone();
        let cause_ended = lock(&core.build_preparation_retry).is_empty();
        if resolves != vec![member_id(&alice).to_string()] || !cause_ended || attempts != 2 {
            not_retried.push(format!(
                "{lane:?}: retries asked {resolves:?}, cause ended {cause_ended}, attempts \
                 {attempts} ({answered:?})"
            ));
        }
    }
    assert!(
        not_retried.is_empty(),
        "every lane's door retries the build preparation once, ends Core's cause and \
         attempts once more: {not_retried:#?}"
    );
}

/// Wake or deliver to `identity` on `lane` once, as a host does: what the
/// lane answered.
async fn drive_door_lane(
    runtime: &Arc<IdentityRuntime>,
    identity: &AgentIdentity,
    lane: DoorLane,
) -> Result<(), IdentityRuntimeError> {
    match lane {
        DoorLane::Materialize => runtime.materialize(identity).await.map(|_| ()),
        DoorLane::GovernedInput => runtime
            .send_governed_with_turn_ticket(
                identity,
                None,
                meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new("hello", None)),
                Arc::new(NeverBound),
            )
            .await
            .map(|_| ()),
        DoorLane::SendIngress => runtime.send(identity, &text("hello")).await.map(|_| ()),
        DoorLane::SendTicketed => runtime
            .send_with_turn_ticket(identity, None, &text("hello"), HandlingMode::Queue, None)
            .await
            .map(|_| ()),
        DoorLane::SendAwaitingCommit => runtime
            .send_awaiting_commit(identity, &text("hello"))
            .await
            .map(|_| ()),
        DoorLane::DispatchTicketed => runtime
            .dispatch_with_turn_ticket(
                identity,
                None,
                &crate::identity_first::DispatchInput::system("hello"),
            )
            .await
            .map(|_| ()),
        DoorLane::DispatchPlain => runtime
            .dispatch(
                identity,
                &crate::identity_first::DispatchInput::system("hello"),
            )
            .await
            .map(|_| ()),
    }
}

/// The attempts of `lane` Core has seen: the materialization's wakes, the
/// governed input's wakes before its bind, and every other lane's
/// deliveries, a refused one included.
fn lane_attempts(core: &SeatCore, lane: DoorLane) -> usize {
    match lane {
        DoorLane::Materialize => core.wakes.load(Ordering::SeqCst),
        DoorLane::GovernedInput => core.governed_wakes.load(Ordering::SeqCst),
        DoorLane::SendIngress
        | DoorLane::SendTicketed
        | DoorLane::SendAwaitingCommit
        | DoorLane::DispatchTicketed
        | DoorLane::DispatchPlain => core.delivery_attempts.load(Ordering::SeqCst),
    }
}

/// The door's one step for a host preparation Core keeps that Meta's own
/// records do not name (`HostPreparationPending`), on every delivery lane:
/// the governed input's wake before its bind, the three send lanes
/// (ingress, ticketed, awaiting commit) and the two dispatch lanes
/// (ticketed, plain). Core refuses each lane's first attempt; the door
/// declares the identity once, which ends Core's mark, and attempts once
/// more, so Core sees the lane's attempt twice. (The materialization
/// declares the identity before it wakes it.)
///
/// Pin: a lane that took no door step surfaces Core's refusal, declares
/// nothing and leaves the mark, and one that declared and attempted no more
/// answers the refusal the declaration ended, after one attempt. Every lane
/// is driven, and every lane that does not declare is named.
#[tokio::test]
async fn every_delivery_lane_declares_and_retries_a_host_preparation_once() {
    let mut not_declared = Vec::new();
    for lane in [
        DoorLane::GovernedInput,
        DoorLane::SendIngress,
        DoorLane::SendTicketed,
        DoorLane::SendAwaitingCommit,
        DoorLane::DispatchTicketed,
        DoorLane::DispatchPlain,
    ] {
        let alice = identity("personal:alice");
        let core = Arc::new(SeatCore {
            admits_deliveries: true,
            tracks_turn_output: true,
            ends_host_preparation_at_declaration: true,
            ..SeatCore::default()
        });
        let runtime = runtime_over(None, &core);
        register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        lock(&core.host_pending).insert(alice.clone());
        let applied = core.apply_calls.load(Ordering::SeqCst);
        let attempted = lane_attempts(&core, lane);

        let answered = drive_door_lane(&runtime, &alice, lane).await;

        let declared = core.apply_calls.load(Ordering::SeqCst) - applied;
        let attempts = lane_attempts(&core, lane) - attempted;
        let mark_ended = !lock(&core.host_pending).contains(&alice);
        if declared != 1 || !mark_ended || attempts != 2 {
            not_declared.push(format!(
                "{lane:?}: declared {declared} times, mark ended {mark_ended}, attempts \
                 {attempts} ({answered:?})"
            ));
        }
    }
    assert!(
        not_declared.is_empty(),
        "every delivery lane's door declares the identity once, ends Core's mark and \
         attempts once more: {not_declared:#?}"
    );
}

/// The background warm item of a roster pass a newer pass superseded (its
/// generation is no longer the identity's) answers cancelled, typed: it
/// reports no materialization failure (`None`), and Core is asked for no
/// wake and no declaration.
#[tokio::test]
async fn a_superseded_background_warm_item_answers_cancelled_and_asks_core_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let current = runtime
        .entries
        .read()
        .await
        .get(&alice)
        .expect("alice's entry")
        .bootstrap_generation;
    let (wakes, applied) = (
        core.wakes.load(Ordering::SeqCst),
        core.apply_calls.load(Ordering::SeqCst),
    );
    let (_cancel, mut cancellation) = tokio::sync::watch::channel(false);

    let answered = runtime
        .materialize_for_background(&alice, &mut cancellation, current + 1)
        .await;

    assert!(
        answered.is_none(),
        "a superseded warm item reports nothing: {answered:?}"
    );
    assert_eq!(
        (
            core.wakes.load(Ordering::SeqCst) - wakes,
            core.apply_calls.load(Ordering::SeqCst) - applied
        ),
        (0, 0),
        "Core is asked for nothing"
    );
}

/// When the cancellation lands in an embodiment: before the door's
/// declaration (cancelled already when the step reaches it), or during it
/// (while Core's seat call holds the declaration).
#[derive(Clone, Copy, Debug)]
enum CancelPoint {
    BeforeTheDeclaration,
    DuringTheDeclaration,
}

/// Retire `identity`'s live member in the double, so the door's declaration
/// seats it again through Core's seat call, and hold that call at the
/// gate: the receivers of its arrival and the sender of its release.
fn hold_the_doors_seat_call(
    core: &SeatCore,
    live: &AgentRuntimeId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    core.core.retire(live);
    *lock(&core.seat_gate) = Some((reached_tx, release_rx));
    (reached_rx, release_tx)
}

/// A background warm item cancelled before the door's declaration, or
/// during it, answers cancelled, typed: it reports no materialization
/// failure (`None`), and Core is asked for no wake.
#[tokio::test]
async fn a_background_warm_item_cancelled_before_or_during_its_declaration_answers_cancelled() {
    let mut failed = Vec::new();
    for point in [
        CancelPoint::BeforeTheDeclaration,
        CancelPoint::DuringTheDeclaration,
    ] {
        let alice = identity("personal:alice");
        let core = Arc::new(SeatCore::default());
        let runtime = runtime_over(None, &core);
        let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        let current = runtime
            .entries
            .read()
            .await
            .get(&alice)
            .expect("alice's entry")
            .bootstrap_generation;
        let wakes = core.wakes.load(Ordering::SeqCst);
        let (cancel, mut cancellation) = tokio::sync::watch::channel(false);
        let answered = match point {
            CancelPoint::BeforeTheDeclaration => {
                cancel.send_replace(true);
                runtime
                    .materialize_for_background(&alice, &mut cancellation, current)
                    .await
            }
            CancelPoint::DuringTheDeclaration => {
                let (reached, release) = hold_the_doors_seat_call(&core, &live);
                let warm = tokio::spawn({
                    let runtime = Arc::clone(&runtime);
                    let alice = alice.clone();
                    async move {
                        runtime
                            .materialize_for_background(&alice, &mut cancellation, current)
                            .await
                    }
                });
                tokio::time::timeout(Duration::from_secs(10), reached)
                    .await
                    .expect("the warm's declaration reaches Core's seat call")
                    .expect("the gate signals");
                cancel.send_replace(true);
                release.send(()).expect("release the seat call");
                warm.await.expect("the warm task")
            }
        };
        let woken = core.wakes.load(Ordering::SeqCst) - wakes;
        if answered.is_some() || woken != 0 {
            failed.push(format!(
                "{point:?}: answered {answered:?}, Core woke {woken}"
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "a cancelled warm item answers cancelled and wakes nothing: {failed:#?}"
    );
}

/// A shutdown that lands in a foreground materialization (before the
/// door's declaration, or during it) ends the materialization cancelled and
/// leaves the identity's bootstrap entry Dormant, not marked by the
/// materialization's error; Core is asked for no wake.
#[tokio::test]
async fn a_shutdown_during_a_foreground_materialization_leaves_its_bootstrap_entry_dormant() {
    let mut failed = Vec::new();
    for point in [
        CancelPoint::BeforeTheDeclaration,
        CancelPoint::DuringTheDeclaration,
    ] {
        let alice = identity("personal:alice");
        let core = Arc::new(SeatCore::default());
        let runtime = runtime_over(None, &core);
        let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        ready_bootstrap_entry(&runtime, &alice).await;
        let wakes = core.wakes.load(Ordering::SeqCst);
        let answered = match point {
            CancelPoint::BeforeTheDeclaration => {
                runtime.close_foreground_operations();
                runtime.materialize(&alice).await.map(|_| ())
            }
            CancelPoint::DuringTheDeclaration => {
                let (reached, release) = hold_the_doors_seat_call(&core, &live);
                let materialized = tokio::spawn({
                    let runtime = Arc::clone(&runtime);
                    let alice = alice.clone();
                    async move { runtime.materialize(&alice).await.map(|_| ()) }
                });
                tokio::time::timeout(Duration::from_secs(10), reached)
                    .await
                    .expect("the materialization's declaration reaches Core's seat call")
                    .expect("the gate signals");
                runtime.close_foreground_operations();
                release.send(()).expect("release the seat call");
                materialized.await.expect("the materialization task")
            }
        };
        let state = runtime
            .identity_bootstrap_status()
            .identities
            .get(&alice)
            .map(|entry| entry.state);
        let woken = core.wakes.load(Ordering::SeqCst) - wakes;
        if answered.is_ok() || state != Some(super::IdentityBootstrapState::Dormant) || woken != 0 {
            failed.push(format!(
                "{point:?}: answered {answered:?}, entry {state:?}, Core woke {woken}"
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "a shutdown ends a foreground materialization cancelled with its entry Dormant: \
         {failed:#?}"
    );
}

/// Register `count` identities live (`personal:member-{n}`), the first
/// `held` of them members Core holds for unpublished customizer tools.
async fn register_held_live(
    runtime: &IdentityRuntime,
    core: &SeatCore,
    count: usize,
    held: usize,
) -> Vec<AgentIdentity> {
    let mut identities = Vec::with_capacity(count);
    for n in 0..count {
        let who = identity(&format!("personal:member-{n}"));
        register_live(runtime, &core.core, spec(&who), 0, SessionId::new())
            .await
            .expect("registered live");
        if n < held {
            lock(&core.tools_held).insert(who.clone());
        }
        identities.push(who);
    }
    identities
}

/// A status sweep reads Core's members held for unpublished customizer
/// tools once, whatever the number of identities: `statuses()` and
/// `roster_inspect()` each make one read and answer every identity's
/// pending tools from it, and one identity's status reads only its own
/// member's hold.
///
/// RED before the sweep read them once: each identity's status read Core's
/// whole list again, so a sweep of three identities made three reads.
#[tokio::test]
async fn a_status_sweep_reads_core_s_held_members_once() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 3, 1).await;
    let reads = || core.tools_held_list_reads.load(Ordering::SeqCst);

    let before = reads();
    let statuses = runtime.statuses().await.expect("the statuses read");
    assert_eq!(
        reads() - before,
        1,
        "one sweep, one read of Core's held members"
    );
    let pending = statuses
        .iter()
        .filter(|status| status.customizer_tools_pending.is_some())
        .map(|status| status.identity.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        pending,
        vec![identities[0].clone()],
        "the held identity's tools are pending, the others' are not"
    );

    let before = reads();
    let inspected = runtime.roster_inspect().await.expect("the roster reads");
    assert_eq!(
        reads() - before,
        1,
        "one inspection, one read of Core's held members"
    );
    assert!(
        inspected[&identities[0]]
            .1
            .customizer_tools_pending
            .is_some()
    );

    let before = reads();
    let status = runtime
        .status(&identities[1])
        .await
        .expect("one identity's status reads");
    assert_eq!(
        reads() - before,
        0,
        "one identity's status reads only its own member's hold"
    );
    assert!(status.customizer_tools_pending.is_none());
}

/// One identity's status reports Core's hold of its member: a member Core
/// holds for unpublished customizer tools reads its tools pending (published
/// once the runtime is composed), from one read of that member's hold and
/// no read of Core's whole list; an identity whose member Core does not
/// hold reads nothing pending.
///
/// Pin: a status that read the hold and dropped it would answer nothing
/// pending for the held identity, which the sweep reads pending.
#[tokio::test]
async fn one_identity_s_status_reports_core_s_hold_of_its_member() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 2, 1).await;
    let lists = || core.tools_held_list_reads.load(Ordering::SeqCst);
    let points = || core.tools_held_point_reads.load(Ordering::SeqCst);

    let (lists_before, points_before) = (lists(), points());
    let held = runtime
        .status(&identities[0])
        .await
        .expect("the held identity's status reads");
    assert_eq!(
        held.customizer_tools_pending
            .as_ref()
            .map(|pending| pending.reason.as_str()),
        Some(crate::identity_first::build_preparer::PUBLISHED_ONCE_COMPOSED),
        "the status reports Core's hold of the member"
    );
    assert_eq!(
        points() - points_before,
        1,
        "one read of the member's own hold"
    );
    assert_eq!(
        lists() - lists_before,
        0,
        "no read of Core's whole list of held members"
    );

    let unheld = runtime
        .status(&identities[1])
        .await
        .expect("the other identity's status reads");
    assert!(
        unheld.customizer_tools_pending.is_none(),
        "a member Core does not hold has nothing pending: {unheld:?}"
    );
}

/// A member Core holds Broken waits for no publication. Core keeps the hold
/// of a member whose own grant gate it refused where its host released the
/// hold, so the member is Broken and held at once: its status says Broken
/// and names no unpublished customizer tools beside it, read alone or in a
/// sweep.
///
/// Pin: a status that reported the hold of a Broken member would tell an
/// operator that its tools are published once the runtime is composed,
/// after they were published.
#[tokio::test]
async fn a_broken_member_s_status_names_no_unpublished_customizer_tools() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 2, 2).await;
    core.core.mark_broken(
        &identities[0],
        crate::identity_first::bridge::CoreBrokenMember::new(
            "the grant gate of the member was refused where its host released its run starts",
        ),
    );

    let broken = runtime
        .status(&identities[0])
        .await
        .expect("the broken identity's status reads");
    assert_eq!(broken.state, IdentityLifecycleState::Broken);
    assert!(
        broken.customizer_tools_pending.is_none(),
        "a member Core holds Broken waits for no publication: {broken:?}"
    );
    let held = runtime
        .status(&identities[1])
        .await
        .expect("the held identity's status reads");
    assert!(
        held.customizer_tools_pending.is_some(),
        "a held member that is not Broken still reads its tools pending: {held:?}"
    );

    let pending: Vec<AgentIdentity> = runtime
        .statuses()
        .await
        .expect("the statuses read")
        .into_iter()
        .filter(|status| status.customizer_tools_pending.is_some())
        .map(|status| status.identity)
        .collect();
    assert_eq!(pending, vec![identities[1].clone()]);
}

/// A delivery to a member Core holds Broken and held for unpublished tools
/// asks the customizer for nothing: the member waits for no publication,
/// and what a delivery publishes before Core's dispatch answers Core's
/// refusal, final and with Core's reason. A held member Core does not hold
/// Broken is still asked for.
///
/// Pin: without the read of Core's entry before the customizer is asked,
/// every delivery to the broken member asked the host's customizer and
/// published its tools again before Core's release answered the recorded
/// failure.
#[tokio::test]
async fn a_delivery_to_a_broken_held_member_asks_the_customizer_for_nothing() {
    const CORES_REASON: &str =
        "the grant gate of the member was refused where its host released its run starts";
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let customizer = Arc::new(CountsBuilds::default());
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    let identities = register_held_live(&runtime, &core, 2, 2).await;
    core.core.mark_broken(
        &identities[0],
        crate::identity_first::bridge::CoreBrokenMember::new(CORES_REASON),
    );
    let asked = || customizer.0.load(Ordering::SeqCst);

    // What a delivery does before Core's dispatch: it reads Core's live
    // member, then publishes what is pending for it.
    let mut answers = Vec::new();
    for who in &identities {
        let live = runtime
            .core_live_member(who)
            .await
            .expect("Core's live member reads")
            .expect("Core holds the member");
        let before = asked();
        let answer = runtime
            .publish_pending_customizer_tools(who, live.session_id.as_ref(), "send")
            .await;
        answers.push((asked() - before, answer));
    }

    let (asked_for_broken, broken) = &answers[0];
    assert_eq!(
        *asked_for_broken, 0,
        "the customizer is not asked for a member Core holds Broken: {broken:?}"
    );
    assert!(
        matches!(
            broken,
            Err(IdentityRuntimeError::AdmissionFailed { detail, .. })
                if detail.contains(CORES_REASON)
        ),
        "the delivery is refused final, with Core's reason: {broken:?}"
    );
    let (asked_for_held, held) = &answers[1];
    assert_eq!(
        *asked_for_held, 1,
        "a held member Core does not hold Broken is asked for: {held:?}"
    );
}

/// The status sweep at scale: 800 identities, 400 of them members Core
/// holds for unpublished customizer tools, are answered from one read of
/// Core's held members, by `statuses()` and by `roster_inspect()` alike.
///
/// RED before the sweep read them once: 800 reads of a 400-member list per
/// sweep.
#[tokio::test]
async fn a_status_sweep_of_800_identities_reads_core_s_held_members_once() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_held_live(&runtime, &core, 800, 400).await;
    let reads = || core.tools_held_list_reads.load(Ordering::SeqCst);

    let before = reads();
    let statuses = runtime.statuses().await.expect("the statuses read");
    assert_eq!(
        reads() - before,
        1,
        "800 statuses, one read of Core's held members"
    );
    assert_eq!(statuses.len(), 800);
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.customizer_tools_pending.is_some())
            .count(),
        400
    );

    let before = reads();
    let inspected = runtime.roster_inspect().await.expect("the roster reads");
    assert_eq!(
        reads() - before,
        1,
        "800 identities inspected, one read of Core's held members"
    );
    assert_eq!(inspected.len(), 800);
}

/// A delivery reads Core's hold of its own member only (one point read),
/// never Core's whole list of held members.
///
/// RED before the delivery read only its member: each delivery read Core's
/// whole list.
#[tokio::test]
async fn a_delivery_reads_only_its_own_member_s_hold() {
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 3, 0).await;
    let lists = core.tools_held_list_reads.load(Ordering::SeqCst);
    let points = core.tools_held_point_reads.load(Ordering::SeqCst);

    runtime
        .send(&identities[0], &text("hello"))
        .await
        .expect("the delivery goes through");

    assert_eq!(
        core.tools_held_list_reads.load(Ordering::SeqCst) - lists,
        0,
        "no read of Core's whole list of held members"
    );
    assert_eq!(
        core.tools_held_point_reads.load(Ordering::SeqCst) - points,
        1,
        "one read of the member's own hold"
    );
}

/// A failed read of Core's members held for unpublished customizer tools
/// fails the status read typed, never reads as "none held": the sweep and
/// the inspection answer `MemberHistoryUnavailable`, and one identity's
/// status `IdentityHistoryUnavailable`.
///
/// RED before the read failed closed: the failure read as no member held,
/// and every status said that no tools were pending.
#[tokio::test]
async fn a_failed_read_of_core_s_held_members_fails_the_status_read_typed() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 2, 1).await;
    core.tools_held_reads_fail.store(true, Ordering::SeqCst);

    let swept = runtime.statuses().await;
    assert!(
        matches!(
            &swept,
            Err(IdentityRuntimeError::MemberHistoryUnavailable { detail })
                if detail.contains("unpublished customizer tools")
        ),
        "{swept:?}"
    );
    let inspected = runtime.roster_inspect().await;
    assert!(
        matches!(
            &inspected,
            Err(IdentityRuntimeError::MemberHistoryUnavailable { .. })
        ),
        "{inspected:?}"
    );
    let one = runtime.status(&identities[0]).await;
    assert!(
        matches!(
            &one,
            Err(IdentityRuntimeError::IdentityHistoryUnavailable { identity, .. })
                if identity == &identities[0]
        ),
        "{one:?}"
    );
}

/// A delivery whose read of Core's hold of its member fails is refused,
/// typed and retryable, and delivers nothing: a member whose run starts Core
/// may hold is not admitted behind a hold that did not read.
///
/// RED before the read failed closed: the failure read as no hold, and the
/// delivery went through.
#[tokio::test]
async fn a_delivery_whose_held_member_read_fails_is_refused_retryable() {
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let identities = register_held_live(&runtime, &core, 1, 1).await;
    core.tools_held_reads_fail.store(true, Ordering::SeqCst);

    let refused = runtime.send(&identities[0], &text("hello")).await;

    assert!(
        matches!(
            &refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    assert!(lock(&core.delivered).is_empty(), "nothing was delivered");
}

/// A rotation Core finishes itself leaves no rotation record: a reset whose
/// rotation may have started keeps its record (the rollback mirror), and
/// once Core carries that rotation out on its own (as at the mob's next
/// start), the lifecycle projection reads the rotation's terminal seat and
/// removes the record, as 0.9.10's next roster pass leaves it at rest. A
/// rollback then finds no rotation to drive again.
///
/// RED before the projection removed it: the record stayed for good.
#[tokio::test]
async fn a_rotation_core_finishes_itself_leaves_no_rotation_record() {
    rotation_core_finishes_itself(CoreFinishes::Successor).await;
}

/// The same when the reset's retirement ended before Core seated the fresh
/// life: Core journals that seat as a fresh life after the retired
/// incarnation (`SeatRotation::FreshLifeAfter`), one shape of a reset or a
/// delete a stop interrupted, which Core finishes at the next start, and
/// the lifecycle projection removes the record on it as on a successor's
/// seat.
///
/// Pin: a projection that removed the record on a successor's seat only
/// would keep it here, and a rollback after a later retirement would rotate
/// the identity again.
#[tokio::test]
async fn a_fresh_life_core_seats_after_the_retirement_leaves_no_rotation_record() {
    rotation_core_finishes_itself(CoreFinishes::FreshLifeAfter).await;
}

/// How Core finishes on its own the rotation a reset may have started: by
/// the rotation's terminal step, which retires the live incarnation and
/// seats its successor (`SeatRotation::Successor`), or, once the reset's
/// retirement ended, by a fresh life after the retired incarnation
/// (`SeatRotation::FreshLifeAfter`).
#[derive(Clone, Copy, Debug)]
enum CoreFinishes {
    Successor,
    FreshLifeAfter,
}

/// A reset of alice whose rotation may have started, and Core finishing
/// that rotation on its own as `finishes` says: the record stays after the
/// reset and is gone once the lifecycle projection read Core's seat.
async fn rotation_core_finishes_itself(finishes: CoreFinishes) {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    *lock(&core.rotation_failure) = Some(BridgeError::Mob(
        "the retirement ran past its bound".to_string(),
    ));
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");

    let failed = runtime.reset(&alice).await;
    assert!(
        matches!(
            &failed,
            Err(IdentityRuntimeError::Internal(detail)) if detail.contains("may have started")
        ),
        "{failed:?}"
    );
    runtime.settle_lifecycle_projection().await;
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "the record of a rotation that may have started stays"
    );

    if let CoreFinishes::FreshLifeAfter = finishes {
        // The reset's retirement ends first: no member holds alice when
        // Core seats her fresh life.
        let retiring = core
            .core
            .live_member(&alice)
            .expect("Core's members read")
            .expect("alice's member is retiring");
        core.core.retire(&retiring.agent_runtime_id);
    }
    // Core carries out the rotation it started, on its own.
    let next = AgentRuntimeId::parse(&format!("rt:{alice}:1")).expect("a runtime id");
    core.core.rotate(
        &alice,
        &MemberRuntimeBinding {
            agent_runtime_id: next,
            session_id: Some(SessionId::new()),
        },
        &meerkat_mob::ProfileName::from("personal"),
    );
    let seat = last_seat_rotation(&core.core, &alice);
    let journaled = match finishes {
        CoreFinishes::Successor => {
            matches!(seat, Some(meerkat_mob::SeatRotation::Successor { .. }))
        }
        CoreFinishes::FreshLifeAfter => {
            matches!(seat, Some(meerkat_mob::SeatRotation::FreshLifeAfter { .. }))
        }
    };
    assert!(journaled, "Core journals a {finishes:?} seat: {seat:?}");
    runtime.settle_lifecycle_projection().await;

    assert!(
        rotation_records(&runtime).await.is_empty(),
        "the rotation's terminal seat removed the record ({finishes:?})"
    );
}

/// The rotation Core's journal names on `identity`'s last seat, if any.
fn last_seat_rotation(
    core: &CoreTestMembers,
    identity: &AgentIdentity,
) -> Option<meerkat_mob::SeatRotation> {
    let member = member_id(identity);
    core.journal_page(0, usize::MAX)
        .expect("Core's journal reads")
        .records
        .into_iter()
        .rev()
        .find_map(|record| match record.fact {
            crate::identity_first::bridge::MemberLifecycleFact::Seated {
                member: seated,
                rotation,
                ..
            } if seated == member => Some(rotation),
            _ => None,
        })
        .flatten()
}

/// A held pass whose rollback mark cannot be written is refused, and the
/// host holds none of its identities: the hold extends only once the mirror
/// is written, so a failed write never leaves an identity held for the rest
/// of the process.
///
/// RED before the hold waited for the write: the identity stayed held.
#[tokio::test]
async fn a_failed_rollback_mark_write_leaves_the_identity_unheld() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let state = tempfile::tempdir().expect("a state directory");
    // A file where the marks directory belongs: no mark can be written.
    std::fs::write(
        state
            .path()
            .join(crate::identity_first::HELD_COMPLETION_OWED_DIR),
        b"",
    )
    .expect("the file is written");
    runtime.set_held_completion_state_dir(Some(state.path().to_path_buf()));

    let refused = runtime
        .mark_held_completion_owed(std::slice::from_ref(&alice))
        .await;

    assert!(refused.is_err(), "the mark write fails: {refused:?}");
    assert!(
        !runtime.host_holds(&alice),
        "the failed write left alice unheld"
    );
}

/// An explicit materialization or warm that Core refuses with a refusal
/// that clears on its own puts the identity's bootstrap entry back exactly
/// as it was: active, not warming, and the bootstrap still ready. A refusal
/// that does not clear on its own marks it broken.
#[tokio::test]
async fn a_warm_core_refuses_retryably_puts_the_bootstrap_entry_back_as_it_was() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::WakeTimedOut);
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    ready_bootstrap_entry(&runtime, &alice).await;
    assert!(
        runtime.identity_bootstrap_status().ready,
        "ready before the warm"
    );

    let refused = runtime.materialize(&alice).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    let refused = runtime.warm_tracked(&alice, None).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(core.wakes.load(Ordering::SeqCst), 2, "Core was asked twice");
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        status.identities.get(&alice).map(|entry| entry.state),
        Some(super::IdentityBootstrapState::Active),
        "the entry is back as it was: {status:?}"
    );
    assert_eq!(status.counts.warming, 0, "{status:?}");
    assert!(status.ready, "the bootstrap stays ready: {status:?}");

    // A refusal that does not clear on its own marks the entry broken.
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::Retiring);
    let refused = runtime.materialize(&alice).await;
    assert!(
        matches!(refused, Err(IdentityRuntimeError::AdmissionFailed { .. })),
        "{refused:?}"
    );
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        status.identities.get(&alice).map(|entry| entry.state),
        Some(super::IdentityBootstrapState::Broken),
        "{status:?}"
    );
    assert!(!status.ready, "{status:?}");
}

/// The bootstrap pass's snapshot of one identity whose wake the pass met
/// refused for a cause that is not final (Core left its declaration to its
/// next apply): `Broken` with that cause, and the bootstrap not ready.
/// Answers the pass's generation.
fn broken_bootstrap_entry(runtime: &IdentityRuntime, identity: &AgentIdentity) -> u64 {
    let generation =
        runtime.begin_identity_bootstrap_pending(super::IdentityBootstrapMode::EagerMaterialize);
    runtime.modify_bootstrap_status(Some(generation), |snapshot| {
        snapshot.identities.insert(
            identity.clone(),
            super::IdentityBootstrapEntry {
                state: super::IdentityBootstrapState::Broken,
                error: Some(format!(
                    "identity '{identity}': Core left the identity's declaration to its next \
                     apply; retry the wake"
                )),
                restore: None,
            },
        );
        snapshot.complete = true;
        snapshot.refresh_aggregates();
    });
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (status.counts.broken, status.ready),
        (1, false),
        "the pass left the identity broken and the bootstrap not ready: {status:?}"
    );
    generation
}

/// What the bootstrap snapshot must read of `identity` once it is a live
/// member again: active, with no cause left, and the bootstrap ready.
fn assert_bootstrap_entry_active(runtime: &IdentityRuntime, identity: &AgentIdentity, path: &str) {
    let status = runtime.identity_bootstrap_status();
    let entry = status
        .identities
        .get(identity)
        .unwrap_or_else(|| panic!("{path}: the snapshot still tracks the identity: {status:?}"));
    assert_eq!(
        (
            entry.state,
            entry.error.as_deref(),
            status.counts.broken,
            status.ready
        ),
        (super::IdentityBootstrapState::Active, None, 0, true),
        "{path}: a broken entry and its cause outlived the identity's successful wake: {status:?}"
    );
}

/// An identity a pass settled broken for a refusal that is not final, which
/// a later declaration binds to a session: the declaration settles its views
/// as a wake does, and its bootstrap entry reads active with no cause left.
#[tokio::test]
async fn a_declaration_that_binds_a_broken_identity_reads_its_bootstrap_entry_active() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let alice = identity("personal:alice");
    broken_bootstrap_entry(&runtime, &alice);
    let specs = vec![spec(&alice)];

    let result = crate::identity_first::orchestrator::lazy_register_flow(&runtime, &specs, None)
        .await
        .expect("the pass runs");

    assert!(
        core.session_of(&alice).is_some(),
        "the declaration bound the identity to a session: {:?}",
        result.outcomes.get(&alice)
    );
    assert_bootstrap_entry_active(&runtime, &alice, "a declaration that binds the identity");
}

/// The same for an identity Core answers hosted on its first use: a lazy
/// pass leaves it for that use, and the strict membership a flow's admission
/// asks for creates its member through its host, on the session of its
/// pending first-boot row.
#[tokio::test]
async fn a_hosted_create_of_a_broken_identity_reads_its_bootstrap_entry_active() {
    let placed_identity = identity("personal:placed");
    let session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: placed_identity.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore {
        resumes_onto_session: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(Some(state_dir.path()), &core);
    let specs = vec![placed(&placed_identity)];
    let result = crate::identity_first::orchestrator::lazy_register_flow(&runtime, &specs, None)
        .await
        .expect("the lazy pass runs");
    assert!(
        matches!(
            result.outcomes.get(&placed_identity),
            Some(crate::identity_first::orchestrator::RestoreOutcome::Dormant { .. })
        ),
        "the lazy pass leaves the placed identity for its first use: {:?}",
        result.outcomes.get(&placed_identity)
    );
    broken_bootstrap_entry(&runtime, &placed_identity);

    runtime
        .materialize_all_required()
        .await
        .expect("the required membership is made");

    assert_eq!(
        (
            core.creates.load(Ordering::SeqCst),
            core.resumes.load(Ordering::SeqCst)
        ),
        (0, 1),
        "the host created the member by resuming the row's session"
    );
    assert_eq!(
        core.session_of(&placed_identity).as_ref(),
        Some(&session),
        "on the row's session"
    );
    assert_bootstrap_entry_active(&runtime, &placed_identity, "a hosted create");
}

/// A lazy pass with a background warm over two live identities whose wakes
/// the pass met refused: `alice` for a cause that clears on its own (Core
/// left her declaration to its next apply), `bob` for one that does not.
/// Publishes the pass's snapshot, which starts the pass's warm, and waits
/// for that warm to end. Answers the two causes as the pass recorded them.
async fn install_a_pass_that_refused_two(
    runtime: &Arc<IdentityRuntime>,
    core: &Arc<SeatCore>,
    alice: &AgentIdentity,
    bob: &AgentIdentity,
) -> (String, String) {
    use crate::identity_first::orchestrator::{RestoreFlowResult, RestoreOutcome};

    for identity in [alice, bob] {
        register_live(runtime, &core.core, spec(identity), 0, SessionId::new())
            .await
            .expect("registered live");
    }
    let mode = super::IdentityBootstrapMode::LazyWithBackgroundWarm {
        concurrency: Some(1),
    };
    let generation = runtime.begin_identity_bootstrap_pending(mode.clone());
    {
        let mut entries = runtime.entries.write().await;
        for identity in [alice, bob] {
            entries
                .get_mut(identity)
                .expect("the entry is bound to the pass")
                .bootstrap_generation = generation;
        }
    }
    let clearing = IdentityRuntimeError::IdentityWakeRetryable {
        identity: alice.clone(),
        session_id: None,
        detail: "Core left the identity's declaration to its next apply".to_string(),
    };
    let lasting = IdentityRuntimeError::Internal("the host's build of the member failed".into());
    assert!(
        clearing.clears_on_its_own() && !lasting.clears_on_its_own(),
        "one refusal of each class"
    );
    let causes = (clearing.to_string(), lasting.to_string());
    let result = RestoreFlowResult {
        outcomes: std::collections::BTreeMap::from([
            (alice.clone(), RestoreOutcome::Refused(Arc::new(clearing))),
            (bob.clone(), RestoreOutcome::Refused(Arc::new(lasting))),
        ]),
        managed_edges: Vec::new(),
        unlisted: std::collections::BTreeMap::new(),
        roster_listings_superseded: std::collections::BTreeSet::new(),
    };
    runtime
        .install_identity_bootstrap(generation, mode, &[spec(alice), spec(bob)], &result)
        .await;
    let warm = runtime.bootstrap_task.lock().await.take();
    if let Some(warm) = warm {
        tokio::time::timeout(std::time::Duration::from_secs(30), warm)
            .await
            .expect("the pass's warm ends")
            .expect("the pass's warm does not panic");
    }
    causes
}

/// The pass's own warm asks Core again for an identity the pass settled
/// broken for a refusal that clears on its own, and for no other broken
/// identity: Core answers the first live, so it reads active with no cause
/// left, and the identity whose refusal does not clear stays broken with its
/// cause, never asked.
#[tokio::test]
async fn the_pass_warm_asks_core_again_only_where_the_refusal_clears_on_its_own() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);

    let (_, bob_cause) = install_a_pass_that_refused_two(&runtime, &core, &alice, &bob).await;

    assert_eq!(
        core.wakes.load(Ordering::SeqCst),
        1,
        "the warm asked Core once: for the identity whose refusal clears on its own"
    );
    let status = runtime.identity_bootstrap_status();
    let entry = |identity: &AgentIdentity| {
        status
            .identities
            .get(identity)
            .map(|entry| (entry.state, entry.error.clone()))
    };
    assert_eq!(
        entry(&alice),
        Some((super::IdentityBootstrapState::Active, None)),
        "{status:?}"
    );
    assert_eq!(
        entry(&bob),
        Some((super::IdentityBootstrapState::Broken, Some(bob_cause))),
        "{status:?}"
    );
    assert_eq!(
        (status.counts.broken, status.counts.warming, status.ready),
        (1, 0, false),
        "{status:?}"
    );
}

/// A warm whose second ask Core refuses again in the same class ends after
/// that one ask: the entry stays broken with the cause the pass recorded,
/// nothing reads warming, and nothing is asked a third time.
#[tokio::test]
async fn a_pass_warm_core_refuses_again_leaves_the_entry_broken_and_ends() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore::default());
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::WakeTimedOut);
    let runtime = runtime_over(None, &core);

    let (alice_cause, bob_cause) =
        install_a_pass_that_refused_two(&runtime, &core, &alice, &bob).await;

    assert_eq!(
        core.wakes.load(Ordering::SeqCst),
        1,
        "the warm asked Core once and did not ask again"
    );
    let status = runtime.identity_bootstrap_status();
    let entry = |identity: &AgentIdentity| {
        status
            .identities
            .get(identity)
            .map(|entry| (entry.state, entry.error.clone()))
    };
    assert_eq!(
        entry(&alice),
        Some((super::IdentityBootstrapState::Broken, Some(alice_cause))),
        "the entry keeps the cause the pass recorded: {status:?}"
    );
    assert_eq!(
        entry(&bob),
        Some((super::IdentityBootstrapState::Broken, Some(bob_cause))),
        "{status:?}"
    );
    assert_eq!(
        (status.counts.broken, status.counts.warming, status.ready),
        (2, 0, false),
        "{status:?}"
    );
}

/// A wake that succeeds while an explicit materialization of the identity is
/// running leaves the warming entry to that materialization, so the
/// bootstrap does not read ready before its later steps. What the
/// materialization puts back when it then ends refused for a cause that
/// clears on its own is active, never the broken entry it had replaced.
#[tokio::test]
async fn a_wake_beside_a_running_materialization_leaves_its_warming_entry_to_it() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let generation = broken_bootstrap_entry(&runtime, &alice);

    runtime.mark_bootstrap_materialization_started(&alice, Some(generation));
    runtime.settle_successful_wake(&alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            status.identities.get(&alice).map(|entry| entry.state),
            status.counts.warming,
            status.ready
        ),
        (Some(super::IdentityBootstrapState::Warming), 1, false),
        "the entry stays the running materialization's: {status:?}"
    );

    let refused = IdentityRuntimeError::IdentityWakeRetryable {
        identity: alice.clone(),
        session_id: None,
        detail: "Core's wake timed out".to_string(),
    };
    runtime
        .mark_bootstrap_materialization_finished(&alice, Some(&refused), Some(generation))
        .await;
    assert_bootstrap_entry_active(
        &runtime,
        &alice,
        "a materialization that ended refused after the wake succeeded",
    );
}

/// The eager pass records a refused seat on the identity's entry as its
/// restore progress, beside the cause. Once the identity's wake succeeds the
/// entry reads active and carries neither: a refused restore progress left
/// on an active entry would still name the refusal.
#[tokio::test]
async fn a_successful_wake_clears_the_refused_restore_progress_with_the_cause() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    broken_bootstrap_entry(&runtime, &alice);
    let refused = super::IdentityRestoreProgress::Refused {
        code: -32000,
        kind: Some("identity_wake_retryable".to_string()),
    };
    runtime.publish_restore_progress(
        &alice,
        refused.clone(),
        Some("Core left the identity's declaration to its next apply".to_string()),
    );
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        status
            .identities
            .get(&alice)
            .map(|entry| (entry.state, entry.restore.clone())),
        Some((super::IdentityBootstrapState::Broken, Some(refused))),
        "the eager pass recorded the refused seat: {status:?}"
    );

    runtime.settle_successful_wake(&alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        status.identities.get(&alice).map(|entry| (
            entry.state,
            entry.error.clone(),
            entry.restore.clone()
        )),
        Some((super::IdentityBootstrapState::Active, None, None)),
        "the active entry carries no refusal, as a cause or as restore progress: {status:?}"
    );
    assert!(status.ready, "{status:?}");
}

/// A roster pass over `identity`, which this runtime has registered. With
/// no `refused`, the pass declares nothing for it (its record is its row in
/// the mob's identity store): the pass's flow holds no outcome of it, so its
/// snapshot is settled from Core's reads alone. With one, the pass's wake of
/// the identity was refused with it.
async fn install_a_pass_over(
    runtime: &Arc<IdentityRuntime>,
    identity: &AgentIdentity,
    refused: Option<IdentityRuntimeError>,
) {
    use crate::identity_first::orchestrator::{RestoreFlowResult, RestoreOutcome};

    let mode = super::IdentityBootstrapMode::EagerMaterialize;
    let generation = runtime.begin_identity_bootstrap_pending(mode.clone());
    let result = RestoreFlowResult {
        outcomes: refused
            .map(|error| (identity.clone(), RestoreOutcome::Refused(Arc::new(error))))
            .into_iter()
            .collect(),
        managed_edges: Vec::new(),
        unlisted: std::collections::BTreeMap::new(),
        roster_listings_superseded: std::collections::BTreeSet::new(),
    };
    runtime
        .install_identity_bootstrap(generation, mode, &[spec(identity)], &result)
        .await;
}

/// The bootstrap entry of `identity` as the snapshot reads it now: its
/// state and its cause.
fn bootstrap_entry_of(
    runtime: &IdentityRuntime,
    identity: &AgentIdentity,
) -> (super::IdentityBootstrapState, Option<String>) {
    let status = runtime.identity_bootstrap_status();
    let entry = status
        .identities
        .get(identity)
        .unwrap_or_else(|| panic!("the snapshot tracks the identity: {status:?}"));
    (entry.state, entry.error.clone())
}

/// An identity Core holds no member of, because it awaits `cause`, reads
/// broken after a roster pass, with a cause that says `names`. Core then
/// ends the wait and seats the identity's member in a step of its own: no
/// pass follows and no door of the identity is used. The lifecycle
/// projection reaches the seat in Core's journal, and the entry reads active
/// with no cause left.
async fn core_s_own_seat_raises_the_entry_a_pass_left_broken(
    cause: meerkat_mob::UnseatedEntryCause,
    names: &str,
) {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    lock(&core.unseated).insert(alice.clone(), cause);
    runtime.settle_lifecycle_projection().await;

    install_a_pass_over(&runtime, &alice, None).await;
    let (state, error) = bootstrap_entry_of(&runtime, &alice);
    assert_eq!(
        state,
        super::IdentityBootstrapState::Broken,
        "the pass settles the unseated identity broken: {error:?}"
    );
    assert!(
        error.as_deref().is_some_and(|error| error.contains(names)),
        "the broken entry names what the identity awaits: {error:?}"
    );

    lock(&core.unseated).remove(&alice);
    bind_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        0,
        Some(SessionId::new()),
    )
    .expect("Core seats the identity's member");
    runtime.settle_lifecycle_projection().await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.counts.broken,
            status.ready
        ),
        ((super::IdentityBootstrapState::Active, None), 0, true),
        "the entry stays broken although Core seated the identity's member: {status:?}"
    );
}

/// The end of a host's preparation: Core seats the member of an identity
/// that awaited it, and its bootstrap entry reads active with no further
/// pass and no use of the identity.
#[tokio::test]
async fn a_seat_core_makes_at_a_preparation_s_end_reads_the_broken_entry_active() {
    core_s_own_seat_raises_the_entry_a_pass_left_broken(
        meerkat_mob::UnseatedEntryCause::PreparationPending,
        "awaits its host's preparation",
    )
    .await;
}

/// The same for a seat Core owed the identity and made later.
#[tokio::test]
async fn a_seat_core_owed_an_identity_reads_the_broken_entry_active_once_made() {
    core_s_own_seat_raises_the_entry_a_pass_left_broken(
        meerkat_mob::UnseatedEntryCause::SeatOwed,
        "Core owes the identity its seat",
    )
    .await;
}

/// A seat of a member with no session of its own, on a host that composes a
/// customizer. There is no session to tell the customizer of, so the seat
/// owes no `after_create`; it still raises the identity's bootstrap entry,
/// which a pass had settled broken while Core held no member of it.
#[tokio::test]
async fn a_seat_of_a_member_with_no_session_reads_the_broken_entry_active_and_tells_no_customizer()
{
    let (runtime, core, alice) = a_pass_left_an_unseated_identity_broken().await;
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;

    lock(&core.unseated).remove(&alice);
    bind_live(&core.core, &alice, &spec(&alice).profile, 0, None)
        .expect("Core seats the identity's member with no session of its own");
    runtime.settle_lifecycle_projection().await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.counts.broken,
            status.ready
        ),
        ((super::IdentityBootstrapState::Active, None), 0, true),
        "the entry stays broken although Core seated the identity's member: {status:?}"
    );
    assert_eq!(
        customizer.told(),
        Vec::new(),
        "a seat with no session is nothing to tell the customizer of"
    );
}

/// A seat reached while an explicit materialization of the identity is
/// running leaves the warming entry to that materialization, so the
/// bootstrap does not read ready before its later steps. The seat is not
/// lost: what the materialization puts back when it then ends refused for a
/// cause that clears on its own is active, never the broken entry the pass
/// had settled while Core held no member. No materialization runs on the
/// Core double: the row makes the two marks a materialization makes itself,
/// its start and its end refused.
#[tokio::test]
async fn a_seat_beside_a_running_materialization_leaves_its_warming_entry_to_it() {
    let (runtime, core, alice) = a_pass_left_an_unseated_identity_broken().await;
    let (generation, _) = runtime.identity_bootstrap_status_with_generation();
    runtime.mark_bootstrap_materialization_started(&alice, Some(generation));
    assert_eq!(
        bootstrap_entry_of(&runtime, &alice).0,
        super::IdentityBootstrapState::Warming,
        "the materialization holds the entry warming"
    );

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            status.identities.get(&alice).map(|entry| entry.state),
            status.counts.warming,
            status.ready
        ),
        (Some(super::IdentityBootstrapState::Warming), 1, false),
        "the entry stays the running materialization's: {status:?}"
    );

    let refused = IdentityRuntimeError::IdentityWakeRetryable {
        identity: alice.clone(),
        session_id: None,
        detail: "Core's wake timed out".to_string(),
    };
    runtime
        .mark_bootstrap_materialization_finished(&alice, Some(&refused), Some(generation))
        .await;
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.counts.broken,
            status.ready
        ),
        ((super::IdentityBootstrapState::Active, None), 0, true),
        "a materialization that ended refused after Core seated the member puts back the \
         broken entry: {status:?}"
    );
}

/// A seat is not a member Core vouches for. After a pass settled an
/// identity broken because it awaited its preparation, Core seats its
/// member and holds that member Broken (its restore failed). The lifecycle
/// projection reaches the seat, and the entry keeps the broken state the
/// pass gave it.
#[tokio::test]
async fn a_seat_of_a_member_core_holds_broken_keeps_the_pass_s_broken_entry() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    lock(&core.unseated).insert(
        alice.clone(),
        meerkat_mob::UnseatedEntryCause::PreparationPending,
    );
    runtime.settle_lifecycle_projection().await;
    install_a_pass_over(&runtime, &alice, None).await;
    let settled = bootstrap_entry_of(&runtime, &alice);
    assert_eq!(
        settled.0,
        super::IdentityBootstrapState::Broken,
        "the pass settles the unseated identity broken: {settled:?}"
    );

    lock(&core.unseated).remove(&alice);
    bind_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        0,
        Some(SessionId::new()),
    )
    .expect("Core seats the identity's member");
    core.core.mark_broken(
        &alice,
        crate::identity_first::bridge::CoreBrokenMember::new("the member's restore failed"),
    );
    runtime.settle_lifecycle_projection().await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.ready),
        (settled, false),
        "the seat of a member Core holds Broken raised the entry: {status:?}"
    );
}

/// A seat Core journaled before a pass read Core tells that pass nothing
/// new. Core holds an identity's member seated; the pass's wake of it is
/// refused for good, so the pass settles it broken with that refusal. The
/// lifecycle projection reaches the member's seat only afterwards (the
/// journal did not read before). The entry keeps the pass's broken state
/// and its cause: only a seat Core makes after the pass's reads raises it.
#[tokio::test]
async fn a_seat_journaled_before_a_pass_and_reached_after_it_keeps_the_pass_s_broken_entry() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.settle_lifecycle_projection().await;

    // From here Core's journal does not read: the projection reaches the
    // seat below only once it reads again, after the pass.
    core.journal_pages_fail_before
        .store(u64::MAX, Ordering::SeqCst);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let refusal = IdentityRuntimeError::Internal("the host's build of the member failed".into());
    let settled = (
        super::IdentityBootstrapState::Broken,
        Some(refusal.to_string()),
    );
    install_a_pass_over(&runtime, &alice, Some(refusal)).await;
    assert_eq!(
        bootstrap_entry_of(&runtime, &alice),
        settled,
        "the pass settles the identity broken with its wake's refusal"
    );

    core.journal_pages_fail_before.store(0, Ordering::SeqCst);
    runtime.settle_lifecycle_projection().await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.ready),
        (settled, false),
        "a seat Core journaled before the pass raised the entry the pass settled: {status:?}"
    );
}

/// The pass and Core's seat cross. The pass reads Core's entry of an
/// identity while Core holds no member of it; before the pass publishes its
/// snapshot, Core seats the member and the lifecycle projection has run
/// that seat's side effects. The pass then publishes what it read: broken.
/// No later journal fact comes for that seat, so the pass reads Core's
/// entry of each identity it settled this way once more after it published,
/// and the entry reads active.
#[tokio::test]
async fn a_pass_that_read_core_before_a_seat_and_published_after_it_reads_the_entry_active() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    lock(&core.unseated).insert(
        alice.clone(),
        meerkat_mob::UnseatedEntryCause::PreparationPending,
    );
    runtime.settle_lifecycle_projection().await;

    // The pass reads Core's entry of the identity twice before it settles
    // it (its view, then why no member holds it): the second read is held
    // once Core answered it.
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    *lock(&core.entry_gate) = Some((1, reached_tx, release_rx));
    let pass = install_a_pass_over(&runtime, &alice, None);
    let seat = async {
        tokio::time::timeout(Duration::from_secs(10), reached_rx)
            .await
            .expect("the pass reads Core's entry of the identity")
            .expect("the gate signals");
        lock(&core.unseated).remove(&alice);
        bind_live(
            &core.core,
            &alice,
            &spec(&alice).profile,
            0,
            Some(SessionId::new()),
        )
        .expect("Core seats the identity's member");
        runtime.settle_lifecycle_projection().await;
        release_tx.send(()).expect("release the pass's read");
    };
    tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(pass, seat) })
        .await
        .expect("the pass ends once its read is released");

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.counts.broken,
            status.ready
        ),
        ((super::IdentityBootstrapState::Active, None), 0, true),
        "the pass published the broken state it read before Core's seat, and nothing raised \
         it: {status:?}"
    );
}

/// A runtime whose roster pass settled `personal:alice` broken because she
/// awaits her host's preparation, with the lifecycle projection bound and at
/// the head of Core's journal: the runtime, its Core and the identity.
async fn a_pass_left_an_unseated_identity_broken()
-> (Arc<IdentityRuntime>, Arc<SeatCore>, AgentIdentity) {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    lock(&core.unseated).insert(
        alice.clone(),
        meerkat_mob::UnseatedEntryCause::PreparationPending,
    );
    runtime.settle_lifecycle_projection().await;
    install_a_pass_over(&runtime, &alice, None).await;
    assert_eq!(
        bootstrap_entry_of(&runtime, &alice).0,
        super::IdentityBootstrapState::Broken,
        "the pass settles the unseated identity broken"
    );
    (runtime, core, alice)
}

/// Core ends `identity`'s wait and seats its member in a step of its own,
/// and the lifecycle projection runs that seat's side effects.
async fn core_seats_and_the_projection_reaches_it(
    runtime: &IdentityRuntime,
    core: &SeatCore,
    identity: &AgentIdentity,
) {
    lock(&core.unseated).remove(identity);
    bind_live(
        &core.core,
        identity,
        &spec(identity).profile,
        0,
        Some(SessionId::new()),
    )
    .expect("Core seats the identity's member");
    runtime.settle_lifecycle_projection().await;
}

/// While a new pass is pending, no seat raises an entry: the pending step
/// drops the head the previous pass read, so a seat Core makes before the
/// new pass has read anything is not judged against the earlier pass. The
/// new pass settles the identity itself.
#[tokio::test]
async fn a_seat_during_a_pending_pass_raises_nothing() {
    let (runtime, core, alice) = a_pass_left_an_unseated_identity_broken().await;
    let _pending_generation =
        runtime.begin_identity_bootstrap_pending(super::IdentityBootstrapMode::EagerMaterialize);
    let pending = bootstrap_entry_of(&runtime, &alice);

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.complete),
        (pending, false),
        "a seat raised an entry of a pending pass: {status:?}"
    );
}

/// A seat during the snapshot a new pass begins with raises nothing. The
/// begin step rebuilds every entry from Core's entries (under a lazy mode an
/// identity Core holds no member of starts dormant) and publishes that
/// snapshot with no journal head: the pass has read no head yet, so a seat
/// Core makes now is judged against none. The pass settles the identity
/// itself when it installs its own snapshot.
#[tokio::test]
async fn a_seat_during_the_snapshot_a_pass_begins_with_raises_nothing() {
    use crate::identity_first::orchestrator::RestoreFlowResult;

    let (runtime, core, alice) = a_pass_left_an_unseated_identity_broken().await;
    let mode = super::IdentityBootstrapMode::LazyMaterialize;
    let generation = runtime.begin_identity_bootstrap_pending(mode.clone());
    runtime
        .begin_identity_bootstrap(generation, mode.clone(), &[spec(&alice)])
        .await;
    assert_eq!(
        bootstrap_entry_of(&runtime, &alice),
        (super::IdentityBootstrapState::Dormant, None),
        "the begin step starts an identity Core holds no member of dormant"
    );

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.complete,
            status.ready
        ),
        ((super::IdentityBootstrapState::Dormant, None), false, false),
        "a seat raised an entry of the snapshot the pass began with: {status:?}"
    );

    // The pass declared nothing for the identity (its record is its row):
    // its install reads Core's entry, which now holds the member.
    let result = RestoreFlowResult {
        outcomes: Default::default(),
        managed_edges: Vec::new(),
        unlisted: std::collections::BTreeMap::new(),
        roster_listings_superseded: std::collections::BTreeSet::new(),
    };
    runtime
        .install_identity_bootstrap(generation, mode, &[spec(&alice)], &result)
        .await;
    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (
            bootstrap_entry_of(&runtime, &alice),
            status.counts.broken,
            status.ready
        ),
        ((super::IdentityBootstrapState::Active, None), 0, true),
        "the pass settles the identity Core seated meanwhile: {status:?}"
    );
}

/// A pass that fails before its reads of Core stamps the entries that are
/// not active with its failure. No seat raises an entry of that snapshot:
/// the failed pass read no head, and it keeps none of the pass before it.
#[tokio::test]
async fn a_seat_after_a_pass_that_failed_before_its_reads_raises_nothing() {
    let (runtime, core, alice) = a_pass_left_an_unseated_identity_broken().await;
    let generation =
        runtime.begin_identity_bootstrap_pending(super::IdentityBootstrapMode::EagerMaterialize);
    runtime.fail_identity_bootstrap(
        generation,
        &IdentityRuntimeError::Internal("the roster provider failed".into()),
    );
    let stamped = bootstrap_entry_of(&runtime, &alice);
    assert_eq!(
        stamped.0,
        super::IdentityBootstrapState::Broken,
        "the failed pass stamps the identity: {stamped:?}"
    );

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.ready),
        (stamped, false),
        "a seat raised an entry a failed pass stamped: {status:?}"
    );
}

/// A pass whose read of the head of Core's journal fails keeps no head, so
/// no seat raises an entry of its snapshot: the entry waits for the next
/// pass.
#[tokio::test]
async fn a_seat_after_a_pass_whose_journal_head_did_not_read_raises_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    lock(&core.unseated).insert(
        alice.clone(),
        meerkat_mob::UnseatedEntryCause::PreparationPending,
    );
    runtime.settle_lifecycle_projection().await;
    core.journal_head_failures.store(1, Ordering::SeqCst);
    install_a_pass_over(&runtime, &alice, None).await;
    assert_eq!(
        core.journal_head_failures.load(Ordering::SeqCst),
        0,
        "the pass's read of the journal's head failed"
    );
    let settled = bootstrap_entry_of(&runtime, &alice);
    assert_eq!(
        settled.0,
        super::IdentityBootstrapState::Broken,
        "the pass settles the unseated identity broken: {settled:?}"
    );

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.ready),
        (settled, false),
        "a seat raised an entry of a pass that read no journal head: {status:?}"
    );
}

/// Where Core's entry of the identity cannot be read at its member's seat,
/// the seat raises nothing: a member Core may hold Broken is never read
/// active on a read that could not tell.
#[tokio::test]
async fn a_seat_whose_entry_read_fails_raises_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        entry_read_fails: true,
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Registered as a pass registers an identity whose record is its row:
    // nothing is declared to Core, which holds no member of it.
    runtime.register_locked(spec(&alice)).await;
    runtime.settle_lifecycle_projection().await;
    install_a_pass_over(&runtime, &alice, None).await;
    let settled = bootstrap_entry_of(&runtime, &alice);
    assert_eq!(
        settled.0,
        super::IdentityBootstrapState::Broken,
        "the pass settles the identity it could not read broken: {settled:?}"
    );

    core_seats_and_the_projection_reaches_it(&runtime, &core, &alice).await;

    let status = runtime.identity_bootstrap_status();
    assert_eq!(
        (bootstrap_entry_of(&runtime, &alice), status.ready),
        (settled, false),
        "a seat raised an entry although Core's entry did not read: {status:?}"
    );
}

/// Which seats are news to a snapshot: one past the journal head its pass
/// read, in the same journal. A seat at or below that head is not, and
/// neither is a seat of another journal (the mob was made again between the
/// two reads): the next pass reads that journal's head.
#[tokio::test]
async fn only_a_later_seat_of_the_same_journal_is_news_to_a_snapshot() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    *lock(&runtime.bootstrap_seen_through) = Some(MemberLifecycleJournalHead::new("one", 3));
    assert!(
        !runtime.seat_is_news_to_the_bootstrap("another", 9),
        "a seat of another journal is not news"
    );
    assert_eq!(
        [2, 3, 4].map(|cursor| runtime.seat_is_news_to_the_bootstrap("one", cursor)),
        [false, false, true],
        "only a seat past the head the pass read is news"
    );
}

/// A materialization or warm of a member Core already holds, which Core
/// answers with its Broken verdict carrying a durable resume hold, answers
/// the held refusal on the session Core names, and the identity records it.
/// The door's declaration names no session for a member Core already holds
/// (Core keeps it), so the session is read off Core's refusal; a refusal
/// with no session would read as retryable.
#[tokio::test]
async fn a_held_broken_verdict_on_a_seated_member_answers_the_held_refusal() {
    use meerkat_core::service::DurableResumeHold;

    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    *lock(&core.wake_rejection) = Some((
        ResumeRejectionKind::Held {
            hold: DurableResumeHold::TailHeldForRecovery,
        },
        session.clone(),
    ));

    let held = runtime.materialize(&alice).await;
    match &held {
        Err(IdentityRuntimeError::WakeHeld {
            session_id,
            hold: WakeHold::DurableResume(DurableResumeHold::TailHeldForRecovery),
            ..
        }) => assert_eq!(session_id, &session, "{held:?}"),
        other => panic!("the materialization answers the held refusal: {other:?}"),
    }
    let held = runtime.warm_tracked(&alice, None).await;
    assert!(
        matches!(
            held,
            Err(IdentityRuntimeError::WakeHeld {
                hold: WakeHold::DurableResume(DurableResumeHold::TailHeldForRecovery),
                ..
            })
        ),
        "the warm answers the held refusal: {held:?}"
    );
    let status = runtime.status(&alice).await.expect("identity status");
    assert_eq!(
        status
            .wake_refusal
            .as_ref()
            .map(|refusal| (refusal.remedy, refusal.session_id.clone())),
        Some((
            crate::identity_first::types::WakeRefusalRemedy::OperatorReview,
            session.clone()
        )),
        "the hold is recorded on Core's session: {status:?}"
    );
}

/// A role move on a session that lives in memory only rotates only the
/// member Core decides it for. The pass's first declaration has Core ask for
/// the move's build, which the pass composes with no lifecycle lock held; a
/// reset that moves the identity meanwhile (here, onto another session under
/// the new role) leaves the move nothing to do: Core decides again on the
/// declaration that carries the build and keeps the member where the reset
/// put it, with no release and no second rotation.
#[tokio::test]
async fn an_in_memory_role_move_skips_a_member_moved_while_its_draft_was_built() {
    let alice = identity("personal:alice");
    let planned = SessionId::new();
    let moved = SessionId::new();
    let core = Arc::new(SeatCore {
        sessions_in_memory: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, planned.clone())
        .await
        .expect("registered live");
    runtime
        .set_agent_customizer(Some(Arc::new(MovesWhileBuilding {
            core: Arc::clone(&core),
            identity: alice.clone(),
            session: moved.clone(),
        })))
        .await;
    let mut reviewer = spec(&alice);
    reviewer.profile = meerkat_mob::ProfileName::from("reviewer");

    let outcomes = roster_pass(&runtime, std::slice::from_ref(&reviewer), None).await;

    let (created, _) = pass_binding(&outcomes[&alice]).unwrap_or_else(|| {
        panic!(
            "the stale move is skipped, not refused: {:?}",
            outcomes[&alice]
        )
    });
    assert!(!created, "nothing was rotated or seated");
    assert!(lock(&core.releases).is_empty(), "no release was asked");
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        0,
        "no second rotation"
    );
    assert_eq!(
        core.core
            .live_member(&alice)
            .expect("Core's members read")
            .and_then(|live| live.session_id),
        Some(moved),
        "Core keeps the identity where the reset moved it"
    );
}

/// A host customizer that, while it builds `identity`'s draft, moves the
/// identity in Core onto `session` at the next generation, as a reset that
/// ran meanwhile would.
struct MovesWhileBuilding {
    core: Arc<SeatCore>,
    identity: AgentIdentity,
    session: SessionId,
}

#[async_trait::async_trait]
impl AgentCustomizer for MovesWhileBuilding {
    async fn customize_build(
        &self,
        context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if context.identity != self.identity {
            return Ok(());
        }
        if let Some(live) = self
            .core
            .core
            .live_member(&self.identity)
            .expect("Core's members read")
        {
            self.core.core.retire(&live.agent_runtime_id);
        }
        bind_live(
            &self.core.core,
            &self.identity,
            &spec.profile,
            1,
            Some(self.session.clone()),
        )
        .expect("Core moves the identity");
        Ok(())
    }
}

/// A seeded identity Core already holds on its first-boot row's session (the
/// row is done, and Core's mark still stands) has its host preparation ended
/// by its declaration: the compile declares the row's `Resume` request again,
/// Core keeps the member and carries the request out in the same step, and
/// the row leaves the manifest. Nothing is seated or rotated.
#[tokio::test]
async fn a_seeded_identity_core_already_holds_has_its_host_preparation_ended() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: alice.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    bind_live(
        &core.core,
        &alice,
        &meerkat_mob::ProfileName::from("personal"),
        0,
        Some(session.clone()),
    )
    .expect("Core holds alice");
    lock(&core.host_pending).insert(alice.clone());
    let runtime = runtime_over(Some(state_dir.path()), &core);

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;

    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert!(lock(&core.seat_calls).is_empty(), "nothing is seated");
    assert!(
        !lock(&core.host_pending).contains(&alice),
        "the declaration ended the host preparation Meta asked for"
    );
    assert_eq!(core.generation_of(&alice), Some(0), "nothing was rotated");
    assert_eq!(
        FirstBootManifest::read(state_dir.path()).expect("reads"),
        None,
        "the carried-out row leaves the manifest"
    );
}

/// A delivery to an identity whose first-boot row Meta's own records still
/// hold declares the identity first, with the row's `Resume` request: Core
/// keeps the member it holds on the row's session and carries the request
/// out, which ends its host preparation, so the delivery goes through, and
/// Core is asked for it once. Nothing is seated.
#[tokio::test]
async fn a_delivery_to_a_seeded_identity_ends_its_host_preparation_first() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    // The start found the identity's first-boot row, and asked Core to hold
    // the identity for the row's preparation.
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Resume {
            identity: alice.clone(),
            session: session.clone(),
        }],
    )
    .expect("the manifest writes");
    runtime.set_first_boot_state_dir(Some(state_dir.path().to_path_buf()));
    lock(&core.host_pending).insert(alice.clone());

    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the delivery goes through");

    assert_eq!(
        core.delivery_attempts.load(Ordering::SeqCst),
        1,
        "declared first, the delivery reaches Core once"
    );
    assert!(
        !lock(&core.host_pending).contains(&alice),
        "the delivery's declaration ended the mark"
    );
    assert!(lock(&core.seat_calls).is_empty(), "nothing is seated");
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
    assert_eq!(
        FirstBootManifest::read(state_dir.path()).expect("reads"),
        None,
        "the carried-out row leaves the manifest"
    );
}

/// The door answers Core's typed refusal of a delivery's wake for a host
/// preparation Core keeps that Meta's own first-boot records do not name
/// (`HostPreparationPending`): Meta keeps no copy of Core's mark, so the
/// delivery reaches Core and is refused there; the door declares the
/// identity once, Core ends its mark at that declaration, and the delivery
/// goes through on the door's one retry.
///
/// RED before the door answered Core's refusal: the refusal surfaced, and
/// nothing was declared or retried.
#[tokio::test]
async fn a_delivery_core_refuses_for_a_host_preparation_meta_s_records_do_not_name_is_declared_and_retried()
 {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ends_host_preparation_at_declaration: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    lock(&core.host_pending).insert(alice.clone());
    let applied = core.apply_calls.load(Ordering::SeqCst);

    let delivered = runtime.send(&alice, &text("hello")).await;

    assert!(
        delivered.is_ok(),
        "the delivery goes through on the door's retry: {delivered:?}"
    );
    assert_eq!(
        core.delivery_attempts.load(Ordering::SeqCst),
        2,
        "refused for the host preparation, then delivered on the retry"
    );
    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst) - applied,
        1,
        "the door declared alice once"
    );
    assert!(
        !lock(&core.host_pending).contains(&alice),
        "the declaration ended the mark"
    );
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
}

/// When Core refuses the retried delivery again for its host preparation
/// (the declaration did not end it), the second refusal surfaces typed
/// and retryable: the door declares once and retries once, never in a
/// loop, and nothing is delivered.
///
/// RED before the door answered Core's refusal: the first refusal
/// surfaced, and nothing was declared or retried.
#[tokio::test]
async fn a_second_host_preparation_refusal_after_the_door_declared_surfaces_typed() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    lock(&core.host_pending).insert(alice.clone());
    let applied = core.apply_calls.load(Ordering::SeqCst);

    let refused = runtime.send(&alice, &text("hello")).await;

    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(
        core.delivery_attempts.load(Ordering::SeqCst),
        2,
        "refused, declared, and refused once more"
    );
    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst) - applied,
        1,
        "the door declared alice once"
    );
    assert!(lock(&core.delivered).is_empty(), "nothing was delivered");
}

/// Source guard: Meta keeps no copy of the host preparation Core keeps for
/// an identity (the members it handed the mob as host-pending before its
/// build): the door answers Core's typed refusal instead.
///
/// RED before the copy went: the identity runtime kept `host_pending_seeded`,
/// seeded by both compositions.
#[test]
fn the_door_keeps_no_copy_of_core_s_host_preparation() {
    let sources = [
        ("identity_first/runtime.rs", include_str!("../runtime.rs")),
        (
            "identity_first/runtime/declare.rs",
            include_str!("declare.rs"),
        ),
        ("rpc_gateway.rs", include_str!("../../rpc_gateway.rs")),
        (
            "unified_runtime/builder.rs",
            include_str!("../../unified_runtime/builder.rs"),
        ),
    ];
    for (file, source) in sources {
        let production = production_code(source);
        assert!(
            !production.trim().is_empty(),
            "{file}: no production code was read"
        );
        for name in ["host_pending_seeded", "seed_host_pending"] {
            assert!(
                !production.contains(name),
                "{file} names `{name}`: Core's host preparation is Core's, answered from its \
                 typed wake refusal"
            );
        }
    }
}

/// Source guard: no text probe of the host's build answer remains. The
/// host's refusal is read from its typed form (the gateway builder's
/// structured data, the bridge's typed refusal), on the wake path too: the
/// identity runtime, its bridge and the unified runtime's surface name
/// neither the gateway's callback rendering nor a probe of it.
///
/// RED before the probe went: `is_host_rejected_build_error` matched the
/// gateway's callback rendering.
#[test]
fn no_text_probe_of_the_hosts_build_answer_remains() {
    let sources = [
        ("identity_first/runtime.rs", include_str!("../runtime.rs")),
        (
            "identity_first/runtime/declare.rs",
            include_str!("declare.rs"),
        ),
        (
            "identity_first/runtime/build_preparation.rs",
            include_str!("build_preparation.rs"),
        ),
        ("identity_first/bridge.rs", include_str!("../bridge.rs")),
        (
            "unified_runtime/http.rs",
            include_str!("../../unified_runtime/http.rs"),
        ),
    ];
    for (file, source) in sources {
        let production = production_text(source);
        assert!(
            !production.trim().is_empty(),
            "{file}: no production text was read"
        );
        for probe in ["is_host_rejected_build_error", "callback/build_agent"] {
            assert!(
                !production.contains(probe),
                "{file} names `{probe}`: the host's build refusal is read typed, never from text"
            );
        }
    }
}

/// Source guard: the background warm's cancellation is a typed fact of the
/// embodiment, never read back from an error's text: nothing compares an
/// error's message with `BACKGROUND_WARM_CANCELLED`, the text a cancelled
/// embodiment answers with.
///
/// RED before the cancellation was typed: the foreground materialization
/// and the background warm compared the internal error's text with it.
#[test]
fn the_warm_cancellation_is_never_read_from_an_errors_text() {
    let production = production_code(include_str!("../runtime.rs"));
    assert!(
        !production.trim().is_empty(),
        "identity_first/runtime.rs: no production code was read"
    );
    for probe in [
        "== BACKGROUND_WARM_CANCELLED",
        "BACKGROUND_WARM_CANCELLED ==",
    ] {
        assert!(
            !production.contains(probe),
            "identity_first/runtime.rs compares an error's text with the warm's \
             cancellation (`{probe}`): the cancellation is the embodiment's typed fact"
        );
    }
}

/// The members Meta hands the mob as host-pending before its build name
/// only listed identities Meta seats: a hosted identity (placed, or bound to
/// an external runtime) is never named, since Core seats no such member and
/// no declaration could end its mark.
#[tokio::test]
async fn a_hosted_identity_is_never_handed_to_the_mob_as_host_pending() {
    let local = identity("personal:local");
    let hosted = identity("personal:hosted");
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![
            FirstBootRow::Resume {
                identity: local.clone(),
                session: SessionId::new(),
            },
            FirstBootRow::Resume {
                identity: hosted.clone(),
                session: SessionId::new(),
            },
        ],
    )
    .expect("the manifest writes");
    let location = crate::identity_first::first_boot_manifest::FirstBootLocation::StateDir(
        state_dir.path().to_path_buf(),
    );

    let pending =
        super::host_pending_members_before_build(Some(&location), &[spec(&local), placed(&hosted)])
            .await;

    assert_eq!(pending, vec![member_id(&local)]);
}

/// A reset whose rotation fails after it may have started keeps its
/// rotation record and answers that the rotation may have started: Core
/// finishes the rotation it started from its own record, so the next compile
/// asks Core for no rotation, and the record stays written.
#[tokio::test]
async fn a_reset_that_may_have_started_keeps_its_record_and_no_compile_rotates_it() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    *lock(&core.rotation_failure) = Some(BridgeError::Mob(
        "the retirement ran past its bound".to_string(),
    ));
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");

    let failed = runtime.reset(&alice).await;
    let Err(IdentityRuntimeError::Internal(detail)) = &failed else {
        panic!("the reset answers that its rotation may have started: {failed:?}");
    };
    assert!(detail.contains("may have started"), "{detail}");
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "the record of a rotation that may have started stays"
    );
    let kept = rotation_records(&runtime).await.remove(&alice);
    assert_eq!(
        kept.as_ref()
            .map(|record| (record.verb.as_str(), record.from_generation)),
        Some(("reset", Some(0))),
        "the record names the rotation as 0.9.10 leaves it at rest: {kept:?}"
    );
    let asked = core.rotation_calls.load(Ordering::SeqCst);

    let _ = roster_pass(&runtime, &[spec(&alice)], None).await;

    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        asked,
        "the compile asks Core for no rotation"
    );
    assert!(lock(&core.rotations).is_empty(), "nothing was rotated");
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "the record stays written"
    );
}

/// A reset whose fresh life spec cannot be lowered is refused before Core
/// is asked: Core's journal holds no fact of it, so its record is taken
/// back, and no later compile resets the identity.
#[tokio::test]
async fn a_reset_whose_spec_cannot_be_lowered_leaves_no_rotation_to_carry_out() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    *lock(&core.refuse_before_core) = Some(BridgeError::InvalidInput(
        "lowering the fresh life spec failed".to_string(),
    ));
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");

    let refused = runtime.reset(&alice).await;
    assert!(
        matches!(refused, Err(IdentityRuntimeError::Internal(_))),
        "{refused:?}"
    );
    assert!(
        rotation_records(&runtime).await.is_empty(),
        "the record of a rotation that never started is taken back"
    );
    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "{:?}",
        outcomes[&alice]
    );
    assert!(
        lock(&core.rotations).is_empty(),
        "Core was asked to rotate nobody"
    );
    assert_eq!(core.generation_of(&alice), Some(0));
}

/// `spec(identity)` owing a kickoff (an initial message): Core spawns its
/// fresh life live instead of seating it Dormant.
fn kickoff_spec(identity: &AgentIdentity) -> DurableAgentSpec {
    DurableAgentSpec {
        initial_message: Some(meerkat_core::ContentInput::Text(
            "Start with your kickoff.".to_string(),
        )),
        ..spec(identity)
    }
}

/// A fresh seat that owes a kickoff is Core's live spawn, not a Dormant
/// seat, and the gateway's build check judges that spawn at the roster pass.
/// Refused for its member route (a build off the launch's member auth
/// binding), it is final and typed: the pass and every delivery answer
/// `HostRejectedBuild`, which does not clear on its own, each with one seat
/// asked of Core. Nothing retries the seat in a loop, and nothing is seated
/// or woken.
#[tokio::test]
async fn a_member_route_refusal_of_a_kickoff_seat_is_final_and_typed() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        route_refused: vec![alice.clone()],
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);

    let outcomes = roster_pass(&runtime, &[kickoff_spec(&alice)], None).await;
    let refused = pass_refusal(&outcomes[&alice]).expect("the pass's seat is refused");
    assert!(
        matches!(refused, IdentityRuntimeError::HostRejectedBuild { .. }),
        "{refused:?}"
    );
    assert!(!refused.clears_on_its_own(), "{refused:?}");

    for attempt in 1..=2 {
        let delivered = runtime.send(&alice, &text("hello")).await;
        match delivered {
            Err(refused @ IdentityRuntimeError::HostRejectedBuild { .. }) => {
                assert!(
                    !refused.clears_on_its_own(),
                    "delivery {attempt}: {refused:?}"
                );
            }
            other => panic!("delivery {attempt} answers the final refusal: {other:?}"),
        }
    }
    assert_eq!(
        lock(&core.seat_calls).len(),
        3,
        "one seat per declaration (the pass and each delivery), never retried"
    );
    assert!(core.session_of(&alice).is_none(), "nothing was seated");
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0, "nothing was woken");
    assert!(lock(&core.delivered).is_empty(), "nothing was delivered");
}

/// A reset of an identity Core does not hold that owes a kickoff is Core's
/// live spawn of its fresh life. Refused for its member route, it is final
/// and leaves nothing to carry out: none of the rotation started (Core's
/// journal holds no fact of it), so its record is taken back, a restart
/// hands the mob no host-pending identity for it, and the next pass rotates
/// nothing (its seat, the same live spawn, is refused final again).
#[tokio::test]
async fn a_reset_refused_for_the_member_route_leaves_no_rotation_to_carry_out() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        route_refused: vec![alice.clone()],
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let records = Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(records.clone(), "route-refused".to_string());
    // The pass registers alice; Core refuses her kickoff seat.
    let registered = roster_pass(&runtime, &[kickoff_spec(&alice)], None).await;
    assert!(
        matches!(
            pass_refusal(&registered[&alice]),
            Some(IdentityRuntimeError::HostRejectedBuild { .. })
        ),
        "{:?}",
        registered[&alice]
    );

    match runtime.reset(&alice).await {
        Err(refused @ IdentityRuntimeError::HostRejectedBuild { .. }) => {
            assert!(!refused.clears_on_its_own(), "{refused:?}");
        }
        other => panic!("the reset answers the final refusal: {other:?}"),
    }

    assert!(
        rotation_records(&runtime).await.is_empty(),
        "the refused rotation left no record"
    );
    let host_pending =
        super::host_pending_members_before_build(None, &[kickoff_spec(&alice)]).await;
    assert!(
        host_pending.is_empty(),
        "a restart hands the mob no rotation to carry out: {host_pending:?}"
    );

    let outcomes = roster_pass(&runtime, &[kickoff_spec(&alice)], None).await;
    assert!(
        matches!(
            pass_refusal(&outcomes[&alice]),
            Some(IdentityRuntimeError::HostRejectedBuild { .. })
        ),
        "the pass's seat is the same refused spawn: {:?}",
        outcomes[&alice]
    );
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        1,
        "the reset asked one rotation, and the passes none"
    );
    assert!(lock(&core.rotations).is_empty(), "nothing was rotated");
    assert!(core.session_of(&alice).is_none(), "nothing was seated");
}

/// A pass whose read of Core's member history fails reports the failure as
/// its own error and is never ready: it does not read every identity as
/// dormant.
#[tokio::test]
async fn a_failed_member_history_read_is_the_passs_own_error() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let mode = super::IdentityBootstrapMode::EagerMaterialize;
    let generation = runtime.begin_identity_bootstrap_pending(mode.clone());
    core.history_read_fails.store(true, Ordering::SeqCst);
    let result = crate::identity_first::orchestrator::RestoreFlowResult {
        outcomes: BTreeMap::new(),
        managed_edges: Vec::new(),
        unlisted: BTreeMap::new(),
        roster_listings_superseded: BTreeSet::new(),
    };

    runtime
        .install_identity_bootstrap(generation, mode, &[spec(&alice)], &result)
        .await;

    let status = runtime.identity_bootstrap_status();
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("member history")),
        "{status:?}"
    );
    assert!(!status.ready, "{status:?}");
}

/// Shutdown joins a delivery whose declaration is inside Core's seat call
/// (Core retired the identity's member, so the delivery's door declares it
/// again first): the join waits until Core answers.
#[tokio::test]
async fn shutdown_waits_for_a_door_declaration_inside_cores_seat_call() {
    let alice = identity("personal:alice");
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    core.core.retire(&live);
    *lock(&core.seat_gate) = Some((reached_tx, release_rx));

    let sender = Arc::clone(&runtime);
    let target = alice.clone();
    let send = tokio::spawn(async move {
        sender
            .send_admission_tracked(&target, None, &text("hello"), HandlingMode::Queue, None)
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), reached_rx)
        .await
        .expect("the door's declaration reaches Core's seat call")
        .expect("the gate signals");

    runtime.close_foreground_operations();
    let joiner = Arc::clone(&runtime);
    let mut join = tokio::spawn(async move { joiner.join_foreground_operations().await });
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut join)
            .await
            .is_err(),
        "shutdown waits while the seat call is in Core"
    );

    release_tx.send(()).expect("release the seat call");
    tokio::time::timeout(Duration::from_secs(10), join)
        .await
        .expect("shutdown joins once Core answers")
        .expect("the join task");
    let _ = send.await.expect("the send task");
    assert!(
        core.session_of(&alice).is_some(),
        "Core's seat committed before the join returned"
    );
}

/// Install a retirement hook on `runtime` that records each incarnation it
/// hears of, and answers at once; the record.
fn recording_hook(runtime: &IdentityRuntime) -> Arc<StdMutex<Vec<RetiredIdentityMember>>> {
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let observer: RetiredMemberObserver = Arc::new(move |retired| {
        lock(&recorded).push(retired);
        Box::pin(async { Ok(()) })
    });
    runtime.set_retired_member_observer(Some(observer));
    seen
}

/// A complete roster that no longer lists an identity has Core unlist it:
/// Core's seal retires its member, the identity leaves the registry, and the
/// host's retirement hook hears of that retirement once, from Core's
/// journal through the lifecycle projection. The next complete roster
/// unlists nothing, and the hook hears nothing more.
#[tokio::test]
async fn a_seal_unlisting_reaches_the_retirement_hook_once() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    for who in [&alice, &bob] {
        register_live(&runtime, &core.core, spec(who), 0, SessionId::new())
            .await
            .expect("registered live");
    }
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (memory, tracker) = memory_reading(memory_dir.path(), Arc::new(ReadSessions::default()));
    let retired = core.session_of(&bob).expect("live seat").to_string();
    memory.note_current_session(&bob, &retired);
    tracker.observe_dispatched_tool_result(bob.as_str(), "web_search", None);
    assert!(tracker.identity_taint(bob.as_str()).is_some());
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    let pass = runtime
        .declare_roster_pass(
            &[spec(&alice)],
            true,
            true,
            None,
            HostedIdentities::CreateNow,
        )
        .await;
    assert!(
        matches!(
            pass.unlisted.get(&bob),
            Some(crate::identity_first::bridge::UnlistedIdentityAnswer::Retired)
        ),
        "{:?}",
        pass.unlisted
    );
    assert!(
        core.core
            .live_member(&bob)
            .expect("Core's member read")
            .is_none(),
        "the seal retires the unlisted member"
    );
    assert!(
        !runtime.entries.read().await.contains_key(&bob),
        "the unlisted identity leaves the registry"
    );
    runtime.settle_lifecycle_projection().await;
    let heard = lock(&seen).clone();
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].identity, bob);
    assert!(tracker.identity_taint(bob.as_str()).is_none());
    assert!(tracker.session_taint(&retired).is_some());

    let again = runtime
        .declare_roster_pass(
            &[spec(&alice)],
            true,
            true,
            None,
            HostedIdentities::CreateNow,
        )
        .await;
    assert!(again.unlisted.is_empty(), "{:?}", again.unlisted);
    runtime.settle_lifecycle_projection().await;
    assert_eq!(lock(&seen).len(), 1, "the hook hears the retirement once");
}

/// A customizer that changes no build and records each seat it is told of,
/// once `released` reads true: until then each `after_create` waits.
struct ToldSeats {
    released: tokio::sync::watch::Receiver<bool>,
    told: StdMutex<Vec<(AgentIdentity, SessionId)>>,
}

impl ToldSeats {
    /// A customizer that answers at once.
    fn answering() -> Arc<Self> {
        let (release, released) = tokio::sync::watch::channel(true);
        drop(release);
        Arc::new(Self {
            released,
            told: StdMutex::new(Vec::new()),
        })
    }

    /// A customizer whose calls wait until the returned sender sends true.
    fn held() -> (Arc<Self>, tokio::sync::watch::Sender<bool>) {
        let (release, released) = tokio::sync::watch::channel(false);
        (
            Arc::new(Self {
                released,
                told: StdMutex::new(Vec::new()),
            }),
            release,
        )
    }

    fn told(&self) -> Vec<(AgentIdentity, SessionId)> {
        lock(&self.told).clone()
    }
}

#[async_trait::async_trait]
impl AgentCustomizer for ToldSeats {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        Ok(())
    }

    async fn after_create(
        &self,
        identity: &AgentIdentity,
        session_id: &SessionId,
        _context: &crate::mob_handle_runtime::SessionCreatedContext,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        let mut released = self.released.clone();
        let _ = released.wait_for(|released| *released).await;
        lock(&self.told).push((identity.clone(), session_id.clone()));
        Ok(())
    }
}

/// A transcript source that records each session the distiller reads and
/// answers that the store holds no such session, so no model is asked.
#[derive(Default)]
struct ReadSessions(StdMutex<Vec<String>>);

impl ReadSessions {
    fn reads_of(&self, session: &SessionId) -> usize {
        let session = session.to_string();
        lock(&self.0)
            .iter()
            .filter(|read| **read == session)
            .count()
    }
}

#[async_trait::async_trait]
impl TranscriptSource for ReadSessions {
    async fn read(
        &self,
        session_key: &str,
        _from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        lock(&self.0).push(session_key.to_string());
        Ok(None)
    }
}

/// The distiller's model client: never asked, since no session it reads
/// holds anything.
struct UnaskedClient;

#[async_trait::async_trait]
impl DistillerClientHandle for UnaskedClient {
    async fn client(&self) -> Result<Arc<dyn meerkat_client::LlmClient>, DistillerError> {
        Ok(Arc::new(meerkat_client::TestClient::default()))
    }

    fn invalidate(&self) {}
}

/// Agent memory over a store in `dir`, whose distiller reads sessions
/// through `reads`, and the taint tracker that marks its reset boundaries.
fn memory_reading(
    dir: &std::path::Path,
    reads: Arc<ReadSessions>,
) -> (AgentMemoryRuntimeInjector, crate::SessionTaintTracker) {
    let store = Arc::new(crate::SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
    let tracker = crate::SessionTaintTracker::new(crate::ContentTrustConfig::default());
    let distiller = Arc::new(DistillerEngine::new(
        DistillerProfile::embedded_default(),
        DistillerConfig {
            enabled: true,
            ..DistillerConfig::default()
        },
        Arc::new(UnaskedClient),
        store.clone(),
        store.clone(),
        reads,
        None,
        None,
        "default",
    ));
    let injector = AgentMemoryRuntimeInjector::new(store, AgentMemoryConfig::default())
        .with_taint_tracker(tracker.clone())
        .with_distiller(distiller);
    (injector, tracker)
}

#[async_trait::async_trait]
impl StewardClientHandle for UnaskedClient {
    async fn client(&self) -> Result<Arc<dyn meerkat_client::LlmClient>, StewardError> {
        Ok(Arc::new(meerkat_client::TestClient::default()))
    }

    fn invalidate(&self) {}
}

/// A source of compaction discards that holds none, and records each session
/// whose semantic-memory scope the distiller drops.
#[derive(Default)]
struct DroppedScopes {
    asked: StdMutex<Vec<String>>,
    fail: bool,
}

impl DroppedScopes {
    /// The sessions whose scope was dropped, in order.
    fn dropped(&self) -> Vec<String> {
        lock(&self.asked).clone()
    }
}

#[async_trait::async_trait]
impl CompactionDiscardSource for DroppedScopes {
    async fn read_discards(
        &self,
        _session_key: &str,
        _limit: usize,
    ) -> Result<Vec<DiscardEntry>, DistillerError> {
        Ok(Vec::new())
    }

    async fn drop_scope(&self, session_key: &str) -> Result<usize, DistillerError> {
        lock(&self.asked).push(session_key.to_string());
        if self.fail {
            return Err(DistillerError::Transcript("scope unavailable".into()));
        }
        Ok(1)
    }
}

/// Agent memory over a store in `dir`, whose distiller reads sessions
/// through `reads` and whose steward keeps the exit-interview queue in the
/// same store, and that store.
fn memory_with_exit_interviews(
    dir: &std::path::Path,
    reads: &Arc<ReadSessions>,
) -> (
    AgentMemoryRuntimeInjector,
    Arc<crate::SqliteAgentMemoryStore>,
) {
    memory_with_exit_interviews_over(dir, reads, None)
}

/// [`memory_with_exit_interviews`], whose distiller drops a retired
/// session's semantic-memory scope through `scopes`, when there is one.
fn memory_with_exit_interviews_over(
    dir: &std::path::Path,
    reads: &Arc<ReadSessions>,
    scopes: Option<Arc<dyn CompactionDiscardSource>>,
) -> (
    AgentMemoryRuntimeInjector,
    Arc<crate::SqliteAgentMemoryStore>,
) {
    let store = Arc::new(crate::SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
    let distiller = Arc::new(DistillerEngine::new(
        DistillerProfile::embedded_default(),
        DistillerConfig {
            enabled: true,
            ..DistillerConfig::default()
        },
        Arc::new(UnaskedClient),
        store.clone(),
        store.clone(),
        Arc::clone(reads) as Arc<dyn TranscriptSource>,
        scopes,
        None,
        "default",
    ));
    let steward = Arc::new(StewardEngine::new(
        StewardProfile::embedded_default(),
        StewardConfig {
            enabled: true,
            ..StewardConfig::default()
        },
        Arc::new(UnaskedClient),
        store.clone(),
        Arc::clone(reads) as Arc<dyn TranscriptSource>,
        "default",
    ));
    let injector = AgentMemoryRuntimeInjector::new(store.clone(), AgentMemoryConfig::default())
        .with_distiller(distiller)
        .with_steward(steward);
    (injector, store)
}

/// The exit interviews `store` holds pending for `identity`, each with its
/// cause.
async fn exit_interviews_of(
    store: &crate::SqliteAgentMemoryStore,
    identity: &AgentIdentity,
) -> Vec<String> {
    use crate::memory::StewardStore as _;
    store
        .pending_harvests("default", 64)
        .await
        .expect("read the exit-interview queue")
        .into_iter()
        .filter(|harvest| harvest.identity == identity.as_str())
        .map(|harvest| harvest.cause)
        .collect()
}

/// A retirement hook on `runtime` that records each incarnation it hears
/// of, and answers for an incarnation of `held` only once `gate` has a
/// permit: the projection that calls it waits inside it until then.
fn hook_held_on(
    runtime: &IdentityRuntime,
    held: &AgentIdentity,
    gate: &Arc<tokio::sync::Semaphore>,
) -> Arc<StdMutex<Vec<RetiredIdentityMember>>> {
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let held = held.clone();
    let gate = Arc::clone(gate);
    let observer: RetiredMemberObserver = Arc::new(move |retired| {
        let holds = retired.identity == held;
        lock(&recorded).push(retired);
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            if holds {
                let _ = gate.acquire().await;
            }
            Ok(())
        })
    });
    runtime.set_retired_member_observer(Some(observer));
    seen
}

/// Wait until the hook `seen` records heard of `identity`.
async fn hook_heard_of(seen: &StdMutex<Vec<RetiredIdentityMember>>, identity: &AgentIdentity) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !lock(seen)
            .iter()
            .any(|retired| retired.identity == *identity)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the hook hears of the identity");
}

/// The causes the hook `seen` records heard for `identity`, each with its
/// generation, in the order heard.
fn heard_of(
    seen: &StdMutex<Vec<RetiredIdentityMember>>,
    identity: &AgentIdentity,
) -> Vec<(String, u64)> {
    lock(seen)
        .iter()
        .filter(|retired| retired.identity == *identity)
        .map(|retired| (retired.cause.as_str().to_string(), retired.generation))
        .collect()
}

/// A role move on a session that lives in memory only rotates the identity
/// onto a fresh session under the roster profile. The retirement hook hears
/// of the incarnation that ended as a role move (`role_move`), never as a
/// reset. The session the move left is distilled once, as a retirement's
/// is, and no reset boundary quarantines what it held: nobody asked for a
/// clean slate.
///
/// RED before a role move had a cause of its own: the move recorded a
/// reset's intent, so the hook heard `reset`, and the session it left was
/// marked a reset boundary.
#[tokio::test]
async fn a_role_move_reaches_the_retirement_hook_as_a_role_move() {
    let alice = identity("personal:alice");
    let planned = SessionId::new();
    let core = Arc::new(SeatCore {
        sessions_in_memory: true,
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    // As the identity context that serves a runtime binds it.
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, planned.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;
    let mut reviewer = spec(&alice);
    reviewer.profile = meerkat_mob::ProfileName::from("reviewer");

    let outcomes = roster_pass(&runtime, std::slice::from_ref(&reviewer), None).await;
    let (created, _) = pass_binding(&outcomes[&alice])
        .unwrap_or_else(|| panic!("the role move rotates the identity: {:?}", outcomes[&alice]));
    assert!(created, "the move rotated the member");
    assert_ne!(
        core.session_of(&alice),
        Some(planned.clone()),
        "the identity runs on a fresh session"
    );
    runtime.settle_lifecycle_projection().await;

    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].identity, alice);
    assert_eq!(calls[0].cause.as_str(), "role_move", "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].role, meerkat_mob::ProfileName::from("personal"));
    assert_eq!(calls[0].session_id.as_ref(), Some(&planned));
    assert_eq!(
        reads.reads_of(&planned),
        1,
        "the session the move left is distilled once"
    );
    assert_eq!(
        tracker.evidence_quarantine_reason(&planned.to_string()),
        None,
        "no reset boundary quarantines the session a role move left"
    );
}

/// The first declaration of a runtime whose lifecycle projection has no
/// cursor yet, and cannot start one because the head of Core's journal does
/// not read, is refused, retryable, with nothing asked of Core: a seat Core
/// committed before the projection's first cursor would lie behind it, and
/// its `after_create` would never be told. The next pass, once the head
/// reads, seats the identity, and the projection tells its seat.
///
/// RED before such a declaration was refused: it seated the identity anyway,
/// and the cursor the next one started at the head lay past the seat.
#[tokio::test]
async fn a_declaration_before_the_projection_s_first_cursor_is_refused_then_told() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        journal_head_failures: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    let refused = pass_refusal(&outcomes[&alice]).unwrap_or_else(|| {
        panic!(
            "the pass is refused before the projection's first cursor: {:?}",
            outcomes[&alice]
        )
    });
    // Whether the refusal reads retryable is checked last, once the rest of
    // the row has run.
    let retryable = (refused.clears_on_its_own(), format!("{refused:?}"));
    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst),
        0,
        "nothing was asked of Core"
    );

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "the next pass seats: {:?}",
        outcomes[&alice]
    );
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        customizer.told(),
        vec![(
            alice.clone(),
            core.session_of(&alice).expect("Core binds the seat")
        )],
        "the seat is told once"
    );
    assert!(retryable.0, "retryable: {}", retryable.1);
}

/// The roster stops listing an identity, and Core refuses its member's
/// retirement before any of it started; then the roster lists the identity
/// again. The pass that lists it takes back what the unlisting recorded for
/// the incarnation it never ended, so a later retirement of that
/// incarnation no Meta verb asked for (a host's own retire) owes nothing:
/// the hook never hears `unlisted` for an identity the roster lists.
///
/// RED before a pass took a stale unlisting back: its record outlived the
/// relist, and the host's retire of the same incarnation reached the hook
/// as `unlisted`.
#[tokio::test]
async fn a_relisted_identity_s_stale_unlisting_owes_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        refuse_next_retires: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
    let context = IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        None,
        None,
    );
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    assert!(roster.remove(&alice));
    let _ = context.refresh_desired_topology().await;
    assert!(
        core.core
            .live_member(&alice)
            .expect("Core's members read")
            .is_some(),
        "Core refused the retire: the member stays live"
    );
    roster.upsert(spec(&alice));
    let _ = context.refresh_desired_topology().await;

    // A retirement of the same incarnation no Meta verb asked for.
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let calls = lock(&seen).clone();
    assert!(
        calls.is_empty(),
        "a listed identity's stale unlisting reaches no hook: {calls:?}"
    );
}

/// A delete's rotation fails in a way that leaves unknown whether Core
/// started it, so what the delete owes stays recorded; a reset Core then
/// refuses before any of it started takes its own record back and puts the
/// delete's back, as it puts back the delete's rotation record. When Core
/// finishes the delete's rotation from its own record, the hook hears of
/// the incarnation it ended as a delete's.
///
/// RED before the refused step put back what the earlier one recorded: the
/// reset's record replaced the delete's, and taking it back left none, so
/// the rotation Core finished reached the hook as a host's own.
#[tokio::test]
async fn a_refused_step_puts_back_what_an_earlier_step_recorded() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        rotation_failure: StdMutex::new(Some(BridgeError::Mob(
            "the rotation's answer was lost".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    runtime
        .delete_identity_tracked(&alice)
        .await
        .expect_err("the delete's rotation failed");
    core.refuse_next_rotations.store(1, Ordering::SeqCst);
    runtime
        .reset_tracked(&alice)
        .await
        .expect_err("Core refused the reset before any of it started");
    // Core finishes the rotation it started: the retirement ends, and the
    // next incarnation is seated, naming it.
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("Core finishes the delete's rotation");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "delete", "{calls:?}");
}

/// A runtime that starts over the projection a stopped predecessor left
/// behind owes that predecessor's side effects: here the `after_create` of
/// a thousand seats. Its settle (what an identity bootstrap waits for before
/// it answers) waits only for the steps the runtime itself takes, so it
/// answers while the thousand calls are still held; once the customizer
/// answers, they all run in the background, each once.
///
/// RED before a predecessor's backlog drained in the background: the settle
/// ran every owed side effect first, so it waited for all thousand calls.
#[tokio::test(flavor = "multi_thread")]
async fn a_predecessor_s_backlog_drains_without_holding_the_settle() {
    const OWED: usize = 1000;
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let specs = (0..OWED)
        .map(|index| spec(&identity(&format!("personal:owed-{index:04}"))))
        .collect::<Vec<_>>();
    {
        // The predecessor's roster pass seats every identity, and the
        // predecessor stops before its projection ran.
        let predecessor = runtime_over(None, &core);
        predecessor.set_identity_records(Arc::clone(&records), "backlog".to_string());
        let outcomes = roster_pass(&predecessor, &specs, None).await;
        assert!(
            outcomes
                .values()
                .all(|outcome| pass_binding(outcome).is_some()),
            "the predecessor seats every identity"
        );
    }
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "backlog".to_string());
    let (customizer, release) = ToldSeats::held();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    runtime.bind_lifecycle_projection(None);
    register_all(&runtime, &specs).await;

    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the settle answers while the predecessor's side effects are still owed");
    assert!(
        customizer.told().is_empty(),
        "the owed calls are still held"
    );
    release.send(true).expect("release the owed calls");
    let deadline = tokio::time::Instant::now() + Duration::from_mins(2);
    while customizer.told().len() < OWED {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the backlog did not drain: {} of {OWED} told",
            customizer.told().len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let told = customizer
        .told()
        .into_iter()
        .map(|(identity, _)| identity)
        .collect::<BTreeSet<_>>();
    assert_eq!(told.len(), OWED, "each owed seat is told once");
    assert_eq!(customizer.told().len(), OWED, "and no seat twice");
}

/// A reset of an identity whose live member a host made directly on the mob
/// under the identity's member id (no identity-first spawn: its binding
/// carries neither the durable-identity marker nor the identity's label)
/// records nothing for that member: the reset's rotation retires it, and
/// neither the retirement hook nor the identity's memory hears of it.
///
/// RED before a step recorded what it owes only for a member the identity
/// spawned: the reset recorded its intent for the host's member, so the
/// projection told the hook `reset` with that member's runtime id and
/// distilled its session into the identity's memory.
#[tokio::test]
async fn a_reset_over_a_member_the_host_made_records_nothing_for_it() {
    let alice = identity("personal:alice");
    let hosted = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, hosted.clone())
        .await
        .expect("registered live");
    core.core.mark_host_made(&alice);
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, _tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;

    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(
        reads.reads_of(&hosted),
        0,
        "nothing of the host's member is distilled into the identity's memory"
    );
}

/// The compaction discard the budget holder's run harvests: its model call
/// waits for the row's gate, so that run holds the realm's background budget
/// until then.
const BUDGET_HOLDER_DISCARD: &str = "BUDGET-HOLDER the distiller run that holds the budget";

/// The session whose compactions the budget holder's run harvests.
const BUDGET_HOLDER_SESSION: &str = "budget-holder-session";

/// The compaction discard the memory of `session_key` holds.
fn discard_of(session_key: &str) -> String {
    format!("DISCARD of {session_key}")
}

/// A source of compaction discards that holds one for every session
/// ([`discard_of`]), the budget holder's for its session, and records each
/// session whose discards the distiller reads.
#[derive(Default)]
struct OneDiscardEach(StdMutex<Vec<String>>);

impl OneDiscardEach {
    fn reads_of(&self, session: &SessionId) -> usize {
        let session = session.to_string();
        lock(&self.0)
            .iter()
            .filter(|read| **read == session)
            .count()
    }
}

#[async_trait::async_trait]
impl CompactionDiscardSource for OneDiscardEach {
    async fn read_discards(
        &self,
        session_key: &str,
        _limit: usize,
    ) -> Result<Vec<DiscardEntry>, DistillerError> {
        lock(&self.0).push(session_key.to_string());
        let content = if session_key == BUDGET_HOLDER_SESSION {
            BUDGET_HOLDER_DISCARD.to_string()
        } else {
            discard_of(session_key)
        };
        Ok(vec![DiscardEntry {
            content,
            range: Some((0, 1)),
        }])
    }
}

/// The distiller's model in the rows whose distiller runs meet a busy
/// background budget: it answers every extraction with no op, noting the
/// evidence it was shown, and answers the budget holder's
/// ([`BUDGET_HOLDER_DISCARD`]) only once its gate has a permit.
struct GatedModel {
    shown: StdMutex<Vec<String>>,
    holding: AtomicBool,
    gate: tokio::sync::Semaphore,
}

impl GatedModel {
    fn new() -> Self {
        Self {
            shown: StdMutex::new(Vec::new()),
            holding: AtomicBool::new(false),
            gate: tokio::sync::Semaphore::new(0),
        }
    }

    /// Whether the budget holder's run is inside its model call.
    fn holding(&self) -> bool {
        self.holding.load(Ordering::SeqCst)
    }

    /// Let the budget holder's run have its answer.
    fn open(&self) {
        self.gate.add_permits(1);
    }

    /// Whether an extraction the model answered was shown `evidence`.
    fn was_shown(&self, evidence: &str) -> bool {
        lock(&self.shown)
            .iter()
            .any(|shown| shown.contains(evidence))
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for GatedModel {
    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        use futures::StreamExt as _;
        let shown = request
            .messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let holds = shown.contains(BUDGET_HOLDER_DISCARD);
        if holds {
            self.holding.store(true, Ordering::SeqCst);
        }
        let answered = futures::stream::once(async move {
            if holds {
                let _ = self.gate.acquire().await;
            }
            lock(&self.shown).push(shown);
        })
        .filter_map(|()| async {
            None::<Result<meerkat_client::LlmEvent, meerkat_client::LlmError>>
        });
        Box::pin(answered.chain(futures::stream::iter(vec![
            Ok(meerkat_client::LlmEvent::TextDelta {
                delta: "[]".to_string(),
                meta: None,
            }),
            Ok(meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ])))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The distiller's model client: `GatedModel`.
struct GatedModelHandle(Arc<GatedModel>);

#[async_trait::async_trait]
impl DistillerClientHandle for GatedModelHandle {
    async fn client(&self) -> Result<Arc<dyn meerkat_client::LlmClient>, DistillerError> {
        Ok(Arc::clone(&self.0) as Arc<dyn meerkat_client::LlmClient>)
    }

    fn invalidate(&self) {}
}

/// Agent memory over a store in `dir`, whose distiller reads compaction
/// discards through `discards` and transcripts through `reads`, and asks
/// `model`; and that distiller.
fn memory_harvesting(
    dir: &std::path::Path,
    reads: &Arc<ReadSessions>,
    discards: &Arc<OneDiscardEach>,
    model: &Arc<GatedModel>,
) -> (AgentMemoryRuntimeInjector, Arc<DistillerEngine>) {
    let store = Arc::new(crate::SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
    let distiller = Arc::new(DistillerEngine::new(
        DistillerProfile::embedded_default(),
        DistillerConfig {
            enabled: true,
            ..DistillerConfig::default()
        },
        Arc::new(GatedModelHandle(Arc::clone(model))),
        store.clone(),
        store.clone(),
        Arc::clone(reads) as Arc<dyn TranscriptSource>,
        Some(Arc::clone(discards) as Arc<dyn CompactionDiscardSource>),
        None,
        "default",
    ));
    let injector = AgentMemoryRuntimeInjector::new(store, AgentMemoryConfig::default())
        .with_distiller(Arc::clone(&distiller));
    (injector, distiller)
}

/// An error hook that keeps every event it is handed.
fn keeping_errors(
    errors: &Arc<StdMutex<Vec<crate::unified_runtime::types::ErrorEvent>>>,
) -> crate::unified_runtime::ErrorHook {
    let errors = Arc::clone(errors);
    Arc::new(move |event| {
        lock(&errors).push(event);
        Box::pin(async {})
    })
}

/// The `lifecycle_effect_failed` events the error hook kept in `errors`,
/// once it kept one, waiting at most 10 s: the runtime calls the hook on a
/// task of its own (`IdentityRuntime::emit_error`), which may run after the
/// lifecycle projection settled.
async fn reported_effect_failures(
    errors: &StdMutex<Vec<crate::unified_runtime::types::ErrorEvent>>,
) -> Vec<crate::unified_runtime::types::ErrorEvent> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let reported = lock(errors)
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    crate::unified_runtime::types::ErrorEvent::LifecycleEffectFailed { .. }
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        if !reported.is_empty() {
            return reported;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no lifecycle_effect_failed reached the error hook within 10 s"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Start a distiller run that holds the realm's background budget: a harvest
/// of the budget holder's session, inside its model call until `model`'s
/// gate opens. Answers once the run holds the budget.
async fn hold_the_budget(
    distiller: &Arc<DistillerEngine>,
    model: &GatedModel,
) -> tokio::task::JoinHandle<crate::memory::distiller::DistillOutcome> {
    let holder = tokio::spawn({
        let distiller = Arc::clone(distiller);
        async move {
            distiller
                .distill_now(
                    "personal:holder",
                    BUDGET_HOLDER_SESSION,
                    crate::memory::distiller::DistillCause::Compaction,
                )
                .await
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !model.holding() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the budget holder's run never reached its model"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    holder
}

/// A reset's harvest of the compactions the session it retires holds, while
/// another distiller run holds the realm's background budget, is not ended
/// by the budget: a denial is no failed attempt. The harvest waits for the
/// budget, and once the other run ends it harvests the discards; nothing is
/// recorded or reported as failed.
///
/// RED before a denial of the budget was a busy answer: each denial counted
/// as a failed attempt, so the harvest ended failed after its attempts
/// (`lifecycle_effect_failed`, "budget denied: concurrency ceiling
/// reached"), and the discards were never harvested.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_s_harvest_waits_for_a_busy_budget_and_harvests_once_it_frees() {
    let alice = identity("personal:alice");
    let retired = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    // Short pauses between attempts, and a deadline no attempt here reaches.
    runtime.set_lifecycle_effect_limits(Duration::from_secs(30), 2);
    register_live(&runtime, &core.core, spec(&alice), 0, retired.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let discards = Arc::new(OneDiscardEach::default());
    let model = Arc::new(GatedModel::new());
    let (memory, distiller) = memory_harvesting(memory_dir.path(), &reads, &discards, &model);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    let holder = hold_the_budget(&distiller, &model).await;
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    let settle = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    // The retirement's harvest read the session's discards, and the budget
    // did not admit its run. Its attempts, 10 ms apart, are long over by the
    // time the other run ends.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while discards.reads_of(&retired) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retirement's harvest never read the session's discards"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    model.open();
    holder.await.expect("the budget holder's run");

    let harvested = discard_of(&retired.to_string());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !model.was_shown(&harvested) {
        if tokio::time::Instant::now() >= deadline {
            let failures = runtime
                .lifecycle_effect_failures(0, 16)
                .await
                .expect("the recorded failures read");
            panic!(
                "the harvest of the compactions the retired session holds never ran once the \
                 budget freed: recorded {failures:?}, reported {:?}",
                lock(&errors)
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::timeout(Duration::from_secs(20), settle)
        .await
        .expect("the projection reaches the journal's head")
        .expect("the settle task");
    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert!(
        failures.is_empty(),
        "nothing is recorded as failed: {failures:?}"
    );
    let reported = lock(&errors)
        .iter()
        .filter(|event| {
            matches!(
                event,
                crate::unified_runtime::types::ErrorEvent::LifecycleEffectFailed { .. }
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        reported.is_empty(),
        "nothing is reported failed: {reported:?}"
    );
}

/// A reset's harvest the realm's background budget does not admit within
/// the harvest's wait ends unrun, with a cause of its own: the record and
/// the error hook say `budget_busy`, no attempt of it failed, and the event
/// reads that the harvest did not run, not that it failed. The session's
/// discards never reached the model.
#[tokio::test(flavor = "multi_thread")]
async fn a_harvest_the_budget_keeps_busy_past_its_wait_ends_unrun_with_its_cause() {
    let alice = identity("personal:alice");
    let retired = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_secs(30), 2);
    runtime.set_lifecycle_effect_budget_wait(Duration::from_millis(300));
    register_live(&runtime, &core.core, spec(&alice), 0, retired.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let discards = Arc::new(OneDiscardEach::default());
    let model = Arc::new(GatedModel::new());
    let (memory, distiller) = memory_harvesting(memory_dir.path(), &reads, &discards, &model);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    let holder = hold_the_budget(&distiller, &model).await;
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    // The harvest waits out its wait, and the projection goes on.
    tokio::time::timeout(
        Duration::from_secs(20),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the harvest's wait ends");

    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert_eq!(failures.len(), 1, "{failures:?}");
    let unrun = &failures[0];
    assert_eq!(
        (unrun.effect, unrun.cause, unrun.attempts),
        (
            crate::runtime::LifecycleEffectKind::CompactionHarvest,
            crate::runtime::LifecycleEffectFailureCause::BudgetBusy,
            0
        ),
        "{unrun:?}"
    );
    assert!(
        unrun.error.contains("did not admit")
            && unrun.error.contains("concurrency ceiling reached"),
        "{unrun:?}"
    );
    // The error hook hears of it on a task of its own, which may run after
    // the settle answered: its report is waited for.
    let reported = reported_effect_failures(&errors).await;
    assert_eq!(reported.len(), 1, "{reported:?}");
    let wire = serde_json::to_value(&reported[0]).expect("the event serializes");
    assert_eq!(wire["cause"], "budget_busy", "{wire}");
    assert_eq!(wire["attempts"], 0, "{wire}");
    let worded = reported[0].to_string();
    assert!(
        worded.contains("did not run") && !worded.contains("failed after"),
        "{worded}"
    );
    assert!(
        !model.was_shown(&discard_of(&retired.to_string())),
        "the session's discards never reached the model"
    );

    model.open();
    holder.await.expect("the budget holder's run");
}

/// What the transcript of `session_key` holds: one message naming it.
fn transcript_of(session_key: &str) -> String {
    format!("TRANSCRIPT of {session_key}")
}

/// A transcript source that holds one message for every session
/// ([`transcript_of`]), the budget holder's ([`BUDGET_HOLDER_DISCARD`]) for
/// its session, and records each session whose transcript the distiller
/// reads.
#[derive(Default)]
struct OneMessageEach(StdMutex<Vec<String>>);

impl OneMessageEach {
    fn reads_of(&self, session: &SessionId) -> usize {
        let session = session.to_string();
        lock(&self.0)
            .iter()
            .filter(|read| **read == session)
            .count()
    }
}

#[async_trait::async_trait]
impl TranscriptSource for OneMessageEach {
    async fn read(
        &self,
        session_key: &str,
        from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        lock(&self.0).push(session_key.to_string());
        let text = if session_key == BUDGET_HOLDER_SESSION {
            BUDGET_HOLDER_DISCARD.to_string()
        } else {
            transcript_of(session_key)
        };
        Ok(Some(TranscriptSlice {
            session_key: session_key.to_string(),
            start_index: from_index,
            end_index: from_index + 1,
            messages: vec![crate::memory::distiller::TranscriptMessage {
                index: from_index,
                role: "user",
                text,
            }],
            head_revision: None,
        }))
    }
}

/// Agent memory over a store in `dir`, whose distiller reads transcripts
/// through `transcripts`, has no compaction discard source (a harvest finds
/// nothing to harvest), and asks `model`; and that distiller.
fn memory_distilling(
    dir: &std::path::Path,
    transcripts: &Arc<OneMessageEach>,
    model: &Arc<GatedModel>,
) -> (AgentMemoryRuntimeInjector, Arc<DistillerEngine>) {
    let store = Arc::new(crate::SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
    let distiller = Arc::new(DistillerEngine::new(
        DistillerProfile::embedded_default(),
        DistillerConfig {
            enabled: true,
            ..DistillerConfig::default()
        },
        Arc::new(GatedModelHandle(Arc::clone(model))),
        store.clone(),
        store.clone(),
        Arc::clone(transcripts) as Arc<dyn TranscriptSource>,
        None,
        None,
        "default",
    ));
    let injector = AgentMemoryRuntimeInjector::new(store, AgentMemoryConfig::default())
        .with_distiller(Arc::clone(&distiller));
    (injector, distiller)
}

/// A reset's distillation of the session it retires, while another
/// distiller run holds the realm's background budget, is not skipped by the
/// budget: it waits for the budget, and distills the transcript once the
/// other run ends; nothing is recorded or reported as failed.
///
/// RED before the distillation waited for the budget: it tried the budget
/// once, and a denial skipped it without a record or a report, so the
/// transcript was never distilled.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_s_distillation_waits_for_a_busy_budget_and_distills_once_it_frees() {
    let alice = identity("personal:alice");
    let retired = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_secs(30), 2);
    register_live(&runtime, &core.core, spec(&alice), 0, retired.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let transcripts = Arc::new(OneMessageEach::default());
    let model = Arc::new(GatedModel::new());
    let (memory, distiller) = memory_distilling(memory_dir.path(), &transcripts, &model);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    // Another distiller run holds the realm's background budget: the
    // distillation of the budget holder's transcript, inside its model call.
    let holder = tokio::spawn({
        let distiller = Arc::clone(&distiller);
        async move {
            distiller
                .distill_now(
                    "personal:holder",
                    BUDGET_HOLDER_SESSION,
                    crate::memory::distiller::DistillCause::Retire,
                )
                .await
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !model.holding() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the budget holder's run never reached its model"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    let settle = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    // The retirement's distillation read the session's transcript, and the
    // budget did not admit its run.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while transcripts.reads_of(&retired) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retirement's distillation never read the session's transcript"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    model.open();
    holder.await.expect("the budget holder's run");

    let distilled = transcript_of(&retired.to_string());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !model.was_shown(&distilled) {
        if tokio::time::Instant::now() >= deadline {
            let failures = runtime
                .lifecycle_effect_failures(0, 16)
                .await
                .expect("the recorded failures read");
            panic!(
                "the distillation of the retired session never ran once the budget freed: \
                 recorded {failures:?}, reported {:?}",
                lock(&errors)
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::timeout(Duration::from_secs(20), settle)
        .await
        .expect("the projection reaches the journal's head")
        .expect("the settle task");
    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert!(
        failures.is_empty(),
        "nothing is recorded as failed: {failures:?}"
    );
    let reported = lock(&errors)
        .iter()
        .filter(|event| {
            matches!(
                event,
                crate::unified_runtime::types::ErrorEvent::LifecycleEffectFailed { .. }
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        reported.is_empty(),
        "nothing is reported failed: {reported:?}"
    );
}

/// A reset's distillation the realm's background budget does not admit
/// within its wait ends unrun, with the cause `budget_busy`: recorded and
/// reported, where a denial skipped it without a word.
#[tokio::test(flavor = "multi_thread")]
async fn a_distillation_the_budget_keeps_busy_past_its_wait_ends_unrun_with_its_cause() {
    let alice = identity("personal:alice");
    let retired = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_secs(30), 2);
    runtime.set_lifecycle_effect_budget_wait(Duration::from_millis(300));
    register_live(&runtime, &core.core, spec(&alice), 0, retired.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let transcripts = Arc::new(OneMessageEach::default());
    let model = Arc::new(GatedModel::new());
    let (memory, distiller) = memory_distilling(memory_dir.path(), &transcripts, &model);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    // Another distiller run holds the realm's background budget: the
    // distillation of the budget holder's transcript, inside its model call.
    let holder = tokio::spawn({
        let distiller = Arc::clone(&distiller);
        async move {
            distiller
                .distill_now(
                    "personal:holder",
                    BUDGET_HOLDER_SESSION,
                    crate::memory::distiller::DistillCause::Retire,
                )
                .await
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !model.holding() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the budget holder's run never reached its model"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    // The distillation waits out its wait, and the projection goes on.
    tokio::time::timeout(
        Duration::from_secs(20),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the distillation's wait ends");

    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert_eq!(failures.len(), 1, "{failures:?}");
    let unrun = &failures[0];
    assert_eq!(
        (unrun.effect, unrun.cause, unrun.attempts),
        (
            crate::runtime::LifecycleEffectKind::Distillation,
            crate::runtime::LifecycleEffectFailureCause::BudgetBusy,
            0
        ),
        "{unrun:?}"
    );
    // The error hook hears of it on a task of its own, which may run after
    // the settle answered: its report is waited for.
    let reported = reported_effect_failures(&errors)
        .await
        .iter()
        .map(|event| serde_json::to_value(event).expect("the event serializes"))
        .collect::<Vec<_>>();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert_eq!(reported[0]["effect"], "distillation", "{reported:?}");
    assert_eq!(reported[0]["cause"], "budget_busy", "{reported:?}");
    assert!(
        !model.was_shown(&transcript_of(&retired.to_string())),
        "the session's transcript never reached the model"
    );

    model.open();
    holder.await.expect("the budget holder's run");
}

/// The mob the runtime of a busy-budget row keeps its records under.
const BUSY_BUDGET_MOB: &str = "busy-budget";

/// A live identity, alice, whose memory has a distiller that reads one
/// compaction discard for every session and no transcript, with the
/// projection prepared over it and the realm's background budget held by
/// another run for the whole row.
struct BusyBudgetRow {
    runtime: Arc<IdentityRuntime>,
    /// The runtime's Core.
    core: Arc<SeatCore>,
    /// The metadata store the runtime keeps its records in, under
    /// [`BUSY_BUDGET_MOB`]: a successor over it and the same Core starts
    /// where the runtime stopped.
    records: Arc<dyn crate::runtime::PersistentMetadataStore>,
    /// Alice's session, which her reset retires.
    session: SessionId,
    discards: Arc<OneDiscardEach>,
    errors: Arc<StdMutex<Vec<crate::unified_runtime::types::ErrorEvent>>>,
    /// The customizer told of each seat.
    customizer: Arc<ToldSeats>,
    /// The other run's hold of the budget, until the row ends.
    _held: crate::memory::guards::BudgetPermit,
    _memory_dir: tempfile::TempDir,
}

async fn alice_with_a_busy_budget() -> BusyBudgetRow {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), BUSY_BUDGET_MOB.to_string());
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let discards = Arc::new(OneDiscardEach::default());
    let model = Arc::new(GatedModel::new());
    let (memory, distiller) = memory_harvesting(memory_dir.path(), &reads, &discards, &model);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;
    let held = distiller
        .hold_budget()
        .expect("the budget admits the holder");
    BusyBudgetRow {
        runtime,
        core,
        records,
        session,
        discards,
        errors,
        customizer,
        _held: held,
        _memory_dir: memory_dir,
    }
}

/// Wait, bounded, until the retirement's harvest of `session` has read the
/// session's discards: it then waits for the budget.
async fn harvest_waits_for_the_budget(discards: &OneDiscardEach, session: &SessionId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while discards.reads_of(session) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retirement's harvest never read the session's discards"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A retirement whose harvest waits for a busy agent memory background
/// budget holds back the side effects Core journaled after it, another
/// identity's `after_create` among them, only briefly: the harvest is given
/// up at the end of its short wait (recorded `budget_busy`), and the seat
/// Core journaled after the retirement is told while the budget is still
/// busy.
///
/// RED before the wait was short: the harvest waited for the budget up to
/// five minutes, and the projection's lane, every identity's later side
/// effects with it, waited with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_budget_wait_holds_another_identity_s_after_create_only_briefly() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let row = alice_with_a_busy_budget().await;
    row.runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    harvest_waits_for_the_budget(&row.discards, &row.session).await;

    // Core journals bob's seat after alice's retirement.
    let outcomes = roster_pass(&row.runtime, &[spec(&bob)], None).await;
    assert!(pass_binding(&outcomes[&bob]).is_some(), "bob is seated");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !row.customizer.told().iter().any(|(told, _)| *told == bob) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob's seat waited out alice's budget wait: told {:?}",
            row.customizer.told()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let failures = row
        .runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert!(
        failures
            .iter()
            .any(|failure| failure.identity == alice.as_str()
                && failure.effect == crate::runtime::LifecycleEffectKind::CompactionHarvest
                && failure.cause == crate::runtime::LifecycleEffectFailureCause::BudgetBusy),
        "alice's harvest is given up, recorded budget_busy: {failures:?}"
    );
}

/// A shutdown while a retirement's harvest waits for a busy budget ends the
/// wait at once: the projection stops well within its share of the
/// shutdown, nothing is recorded or reported for the harvest, and its page
/// still owes it: a successor over the same Core and metadata store runs the
/// harvest again, which reads the session's discards again.
///
/// RED before the wait watched the projection's stop: the shutdown waited
/// out its whole share for the wait, and then aborted the projection.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_ends_a_budget_wait_at_once_and_records_nothing() {
    let alice = identity("personal:alice");
    let row = alice_with_a_busy_budget().await;
    row.runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    harvest_waits_for_the_budget(&row.discards, &row.session).await;

    let started = tokio::time::Instant::now();
    row.runtime
        .stop_lifecycle_projection(started + Duration::from_secs(10))
        .await;
    let stopped_in = started.elapsed();
    assert!(
        stopped_in < Duration::from_secs(3),
        "the shutdown waited {stopped_in:?} for the budget wait"
    );
    let failures = row
        .runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert!(
        failures.is_empty(),
        "nothing is recorded for the stopped wait: {failures:?}"
    );
    let reported = lock(&row.errors)
        .iter()
        .filter(|event| {
            matches!(
                event,
                crate::unified_runtime::types::ErrorEvent::LifecycleEffectFailed { .. }
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        reported.is_empty(),
        "nothing is reported for the stopped wait: {reported:?}"
    );

    // The next start: a successor over the same Core and metadata store,
    // whose budget is free, owes the stopped page and runs the harvest.
    let read_before = row.discards.reads_of(&row.session);
    let successor = runtime_over(None, &row.core);
    successor.set_identity_records(Arc::clone(&row.records), BUSY_BUDGET_MOB.to_string());
    let successor_memory_dir = tempfile::tempdir().expect("memory dir");
    let (successor_memory, _) = memory_harvesting(
        successor_memory_dir.path(),
        &Arc::new(ReadSessions::default()),
        &row.discards,
        &Arc::new(GatedModel::new()),
    );
    successor.set_agent_memory(Some(successor_memory)).await;
    successor.bind_lifecycle_projection(None);
    successor.settle_lifecycle_projection().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while row.discards.reads_of(&row.session) == read_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the successor never ran the harvest the stopped page owed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A shutdown while a retirement's distillation waits for a busy budget
/// ends the wait at once: nothing is recorded or reported for the
/// distillation, and its page still owes it: a successor over the same Core
/// and metadata store runs the distillation again, which reads the
/// session's transcript again. The retirement's harvest finds nothing to
/// harvest, so the distillation is the side effect that waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_ends_a_distillation_s_budget_wait_and_leaves_it_owed() {
    let alice = identity("personal:alice");
    let retired = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), BUSY_BUDGET_MOB.to_string());
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, retired.clone())
        .await
        .expect("registered live");
    let errors = Arc::new(StdMutex::new(Vec::new()));
    runtime.set_error_hook(Some(keeping_errors(&errors)));
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let transcripts = Arc::new(OneMessageEach::default());
    let (memory, distiller) = memory_distilling(
        memory_dir.path(),
        &transcripts,
        &Arc::new(GatedModel::new()),
    );
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;
    // Another run holds the realm's background budget for the whole row.
    let _held = distiller
        .hold_budget()
        .expect("the budget admits the holder");
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset rotates the identity");
    // The distillation read the session's transcript: it then waits for the
    // budget.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while transcripts.reads_of(&retired) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the retirement's distillation never read the session's transcript"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let started = tokio::time::Instant::now();
    runtime
        .stop_lifecycle_projection(started + Duration::from_secs(10))
        .await;
    let stopped_in = started.elapsed();
    assert!(
        stopped_in < Duration::from_secs(3),
        "the shutdown waited {stopped_in:?} for the budget wait"
    );
    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("the recorded failures read");
    assert!(
        failures.is_empty(),
        "nothing is recorded for the stopped wait: {failures:?}"
    );
    let reported = lock(&errors)
        .iter()
        .filter(|event| {
            matches!(
                event,
                crate::unified_runtime::types::ErrorEvent::LifecycleEffectFailed { .. }
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        reported.is_empty(),
        "nothing is reported for the stopped wait: {reported:?}"
    );

    // The next start: a successor over the same Core and metadata store,
    // whose budget is free, owes the stopped page and runs the distillation.
    let read_before = transcripts.reads_of(&retired);
    let successor = runtime_over(None, &core);
    successor.set_identity_records(Arc::clone(&records), BUSY_BUDGET_MOB.to_string());
    let successor_memory_dir = tempfile::tempdir().expect("memory dir");
    let (successor_memory, _) = memory_distilling(
        successor_memory_dir.path(),
        &transcripts,
        &Arc::new(GatedModel::new()),
    );
    successor.set_agent_memory(Some(successor_memory)).await;
    successor.bind_lifecycle_projection(None);
    successor.settle_lifecycle_projection().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while transcripts.reads_of(&retired) == read_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the successor never ran the distillation the stopped page owed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The retirement hook of an incarnation a Meta step ended is called only
/// once that step answered. The projection takes what the step kept for the
/// hook (the registration it read before Core was asked, settled after Core
/// answered) under the identity's lifecycle lock, which the step holds until
/// it answers: a projection that reaches the retirement while the step sits
/// between Core's answer and its own waits for the step.
///
/// RED before the projection took the step's lock: it took what the step
/// kept as soon as Core journaled the retirement, before the step settled
/// it, and called the hook while the step was still in Core.
#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_reaches_the_hook_only_once_its_step_answered() {
    let alice = identity("personal:alice");
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        retire_gate: StdMutex::new(Some((reached_tx, release_rx))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
    let context = Arc::new(IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        None,
        None,
    ));
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    assert!(roster.remove(&alice));
    let pass = tokio::spawn({
        let context = Arc::clone(&context);
        async move { context.refresh_desired_topology().await }
    });
    tokio::time::timeout(Duration::from_secs(10), reached_rx)
        .await
        .expect("the unlisting reaches Core's retire")
        .expect("the gate signals");
    // Core journaled the retirement; the step has not answered yet.
    let settle = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        lock(&seen).is_empty(),
        "the hook waits for the step: {:?}",
        lock(&seen)
    );
    release_tx.send(()).expect("release the retire");
    let _ = pass.await.expect("the pass task");
    settle.await.expect("the settle task");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].cause.as_str(), "unlisted");
}

/// A page of Core's journal that seats many identities is checked against
/// one read of Core's member history: Core answers a read of one identity's
/// binding by folding the whole history, so a read per seat would have a
/// first boot of thousands of identities read it thousands of times before
/// its bootstrap answered. Each seat is told once.
///
/// RED before a page's seats were checked against one read of the history:
/// each seat read its identity's binding, so a thousand seats read Core's
/// member history a thousand times.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_many_seats_reads_core_s_member_history_once() {
    const SEATS: usize = 1000;
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    let specs = (0..SEATS)
        .map(|index| spec(&identity(&format!("personal:seat-{index:04}"))))
        .collect::<Vec<_>>();
    let outcomes = roster_pass(&runtime, &specs, None).await;
    assert!(
        outcomes
            .values()
            .all(|outcome| pass_binding(outcome).is_some()),
        "every identity is seated"
    );
    // From here on, only what the projection reads counts.
    core.history_reads.store(0, Ordering::SeqCst);
    core.binding_reads.store(0, Ordering::SeqCst);
    runtime.bind_lifecycle_projection(None);

    let started = tokio::time::Instant::now();
    tokio::time::timeout(
        Duration::from_mins(1),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the settle answers");
    let settled_in = started.elapsed();

    assert_eq!(customizer.told().len(), SEATS, "each seat is told once");
    let pages = SEATS.div_ceil(meerkat_mob::IDENTITY_ENTRY_PAGE_MAX);
    let reads =
        core.history_reads.load(Ordering::SeqCst) + core.binding_reads.load(Ordering::SeqCst);
    assert!(
        reads <= pages,
        "{reads} reads of Core's member history for {pages} pages of seats (settled in \
         {settled_in:?})"
    );
}

/// A customizer that changes no build and records the identity of each seat
/// it is told of. Once [`Self::hold_next_build`] armed it, the next build of
/// the identity it holds says that it got there, then waits for the release:
/// the step that builds holds the identity's lifecycle lock all the while.
struct HeldBuild {
    held: AgentIdentity,
    gate: StdMutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    told: StdMutex<Vec<AgentIdentity>>,
}

impl HeldBuild {
    fn new(held: &AgentIdentity) -> Arc<Self> {
        Arc::new(Self {
            held: held.clone(),
            gate: StdMutex::new(None),
            told: StdMutex::new(Vec::new()),
        })
    }

    /// Hold the next build of the held identity: the receiver says it got
    /// there, and a send on the sender releases it.
    fn hold_next_build(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, at_build) = oneshot::channel();
        let (release, released) = oneshot::channel();
        *lock(&self.gate) = Some((reached, released));
        (at_build, release)
    }

    fn told(&self) -> Vec<AgentIdentity> {
        lock(&self.told).clone()
    }
}

#[async_trait::async_trait]
impl AgentCustomizer for HeldBuild {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        let gate = if spec.identity == self.held {
            lock(&self.gate).take()
        } else {
            None
        };
        if let Some((reached, released)) = gate {
            let _ = reached.send(());
            let _ = released.await;
        }
        Ok(())
    }

    async fn after_create(
        &self,
        identity: &AgentIdentity,
        _session_id: &SessionId,
        _context: &crate::mob_handle_runtime::SessionCreatedContext,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        lock(&self.told).push(identity.clone());
        Ok(())
    }
}

/// A step that holds an identity's lifecycle lock inside the customizer's
/// build (a reset whose `customize_build` does not answer) holds no other
/// identity's lifecycle side effects back: the projection waits for the lock
/// at most a side effect's deadline, tells the identity's seat with a
/// context derived from its spec, and goes on to the seat Core journaled
/// after it.
///
/// RED before the wait for the lock was bounded: the projection waited for
/// the stuck reset, and every side effect journaled after the identity's
/// seat waited with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_step_stuck_in_its_build_holds_no_other_identity_s_side_effects() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.set_lifecycle_effect_limits(Duration::from_millis(200), 1);
    let customizer = HeldBuild::new(&alice);
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    // Alice's seat is journaled; nothing has projected it yet.
    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(pass_binding(&outcomes[&alice]).is_some(), "alice is seated");

    // A reset of alice holds her lifecycle lock inside the customizer's
    // build.
    let (at_build, release) = customizer.hold_next_build();
    let reset = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let alice = alice.clone();
        async move { runtime.reset_tracked(&alice).await }
    });
    tokio::time::timeout(Duration::from_secs(10), at_build)
        .await
        .expect("the reset reaches the build")
        .expect("the build says so");

    // The projection reaches alice's seat while the reset holds her lock,
    // and Core journals bob's seat after it.
    runtime.bind_lifecycle_projection(None);
    let settle = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let outcomes = roster_pass(&runtime, &[spec(&bob)], None).await;
    assert!(pass_binding(&outcomes[&bob]).is_some(), "bob is seated");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !customizer.told().contains(&bob) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob's seat waited for alice's stuck reset: told {:?}",
            customizer.told()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        customizer.told().contains(&alice),
        "alice's seat is told too, with a context derived from her spec: {:?}",
        customizer.told()
    );
    assert!(
        !reset.is_finished(),
        "the reset is still inside the customizer's build"
    );

    let _ = release.send(());
    reset
        .await
        .expect("the reset task")
        .expect("the reset rotates alice");
    settle.await.expect("the settle task");
}

/// A customizer that changes no build and notes each `after_create` in
/// `order`, as `told {identity}`.
struct OrderedTold {
    order: Arc<StdMutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl AgentCustomizer for OrderedTold {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        Ok(())
    }

    async fn after_create(
        &self,
        identity: &AgentIdentity,
        _session_id: &SessionId,
        _context: &crate::mob_handle_runtime::SessionCreatedContext,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        lock(&self.order).push(format!("told {identity}"));
        Ok(())
    }
}

/// A retirement hook that says when it is first called, and never answers.
fn never_answering_hook(called: oneshot::Sender<()>) -> RetiredMemberObserver {
    let called = Arc::new(StdMutex::new(Some(called)));
    Arc::new(move |_retired| {
        if let Some(called) = lock(&called).take() {
            let _ = called.send(());
        }
        Box::pin(std::future::pending::<Result<(), String>>())
    })
}

/// A retirement hook that says when it is first called, and answers each
/// call once `released` reads true, noting it in `order` then, as
/// `hook {cause} {generation}`.
fn ordering_hook(
    order: &Arc<StdMutex<Vec<String>>>,
    released: tokio::sync::watch::Receiver<bool>,
    called: oneshot::Sender<()>,
) -> RetiredMemberObserver {
    let order = Arc::clone(order);
    let called = Arc::new(StdMutex::new(Some(called)));
    Arc::new(move |retired| {
        if let Some(called) = lock(&called).take() {
            let _ = called.send(());
        }
        let order = Arc::clone(&order);
        let mut released = released.clone();
        Box::pin(async move {
            let _ = released.wait_for(|released| *released).await;
            lock(&order).push(format!(
                "hook {} {}",
                retired.cause.as_str(),
                retired.generation
            ));
            Ok(())
        })
    })
}

/// A predecessor stopped inside the retirement hook of an identity its
/// roster no longer listed, and this runtime's roster lists the identity
/// again: its boot pass seats the identity's next incarnation. The hook the
/// predecessor still owed (`unlisted`, for the incarnation that ended)
/// reaches the host before the next incarnation's `after_create`: one
/// identity's side effects run in journal order across a predecessor's
/// backlog and the steps this runtime takes, so a host never drops what it
/// kept for the unlisted identity after the identity came back.
///
/// RED before the steps of this runtime were held behind an identity's owed
/// backlog: the next incarnation was told while the owed hook still waited,
/// and the hook came after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_predecessor_s_owed_hook_reaches_the_host_before_the_relisted_identity_is_told() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    {
        // The predecessor unlists alice, and stops inside her retirement
        // hook: the hook is still owed.
        let predecessor = runtime_over(None, &core);
        predecessor.set_identity_records(Arc::clone(&records), "ordered".to_string());
        let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
        let context = IdentityFirstRuntimeContext::new(
            Arc::clone(&predecessor),
            Arc::clone(&roster) as Arc<dyn RosterProvider>,
            None,
            None,
            None,
        );
        register_live(&predecessor, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        let (called, hook_called) = oneshot::channel();
        predecessor.set_retired_member_observer(Some(never_answering_hook(called)));
        assert!(roster.remove(&alice));
        let _ = context.refresh_desired_topology().await;
        tokio::time::timeout(Duration::from_secs(10), hook_called)
            .await
            .expect("the unlisting reaches the hook")
            .expect("the hook says so");
        predecessor
            .stop_lifecycle_projection(tokio::time::Instant::now())
            .await;
    }

    let order = Arc::new(StdMutex::new(Vec::new()));
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "ordered".to_string());
    let (release, released) = tokio::sync::watch::channel(false);
    let (called, hook_called) = oneshot::channel();
    runtime.set_retired_member_observer(Some(ordering_hook(&order, released, called)));
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
    let context = IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        Some(Arc::new(OrderedTold {
            order: Arc::clone(&order),
        }) as Arc<dyn AgentCustomizer>),
        None,
    );
    // The boot pass seats alice's next incarnation.
    let _ = context.refresh_desired_topology().await;
    assert!(
        core.core
            .live_member(&alice)
            .expect("Core's members read")
            .is_some(),
        "the pass seats alice again"
    );
    let settle = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    tokio::time::timeout(Duration::from_secs(10), hook_called)
        .await
        .expect("the owed hook is called")
        .expect("the hook says so");
    tokio::time::sleep(Duration::from_millis(300)).await;
    release.send(true).expect("release the hook");
    tokio::time::timeout(Duration::from_secs(10), settle)
        .await
        .expect("the settle task ends")
        .expect("the settle task");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while lock(&order).len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "only {:?} happened",
            lock(&order)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        lock(&order).clone(),
        vec!["hook unlisted 0".to_string(), format!("told {alice}")],
        "the owed hook reaches the host first"
    );
}

/// A declaration of a runtime whose stored projection cursor is there
/// already is not refused when the head of Core's journal does not read: the
/// seat lies past the stored cursor, so the projection's next preparation
/// reads it, and the seat is told.
///
/// RED before the stored cursor was read first: the failed head read
/// refused the declaration, though the stored cursor made the seat safe.
#[tokio::test(flavor = "multi_thread")]
async fn a_declaration_past_a_stored_cursor_is_not_refused_for_an_unread_head() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    {
        // A predecessor stored the projection's cursor.
        let predecessor = runtime_over(None, &core);
        predecessor.set_identity_records(Arc::clone(&records), "stored".to_string());
        predecessor.settle_lifecycle_projection().await;
    }
    core.journal_head_failures.store(1, Ordering::SeqCst);
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "stored".to_string());
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_binding(&outcomes[&alice]).is_some(),
        "the pass seats alice past the stored cursor: {:?}",
        outcomes[&alice]
    );
    runtime.settle_lifecycle_projection().await;
    let session = core.session_of(&alice).expect("Core binds the seat");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while customizer.told().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the seat past the stored cursor was not told"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        customizer.told(),
        vec![(alice.clone(), session)],
        "the seat is told once"
    );
}

/// A projection whose cursor can be neither read nor started, run after run
/// (the head of Core's journal never reads, and no cursor is stored), reads
/// stalled, with what failed, rather than pending: the declarations it
/// refuses would otherwise be its only trace.
///
/// RED before failed preparations counted toward the stall: the status read
/// pending however often they failed.
#[tokio::test]
async fn a_projection_that_cannot_start_reads_stalled() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        journal_head_failures: AtomicUsize::new(usize::MAX),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    for _ in 0..3 {
        let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
        assert!(
            pass_refusal(&outcomes[&alice]).is_some(),
            "with no cursor stored, the declaration is refused: {:?}",
            outcomes[&alice]
        );
    }
    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst),
        0,
        "nothing was asked of Core"
    );
    let status = runtime.lifecycle_projection_status();
    assert_eq!(
        status.state,
        crate::identity_first::LifecycleProjectionState::Stalled,
        "{status:?}"
    );
    assert!(status.degraded(), "{status:?}");
    assert!(
        status
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("head")),
        "the status says what failed: {status:?}"
    );
}

/// A predecessor's backlog whose journal pages keep failing to read reads
/// stalled, with what failed, while the live lane runs fine: the backlog
/// lane's failures count toward the stall as the live lane's do.
///
/// RED before the backlog lane's failures counted: the status read running
/// while the owed side effects never ran.
#[tokio::test]
async fn a_backlog_that_keeps_failing_reads_stalled() {
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let specs = ["personal:alice", "personal:bob"]
        .map(|name| spec(&identity(name)))
        .to_vec();
    {
        // The predecessor's roster pass seats both identities, and the
        // predecessor stops before its projection ran.
        let predecessor = runtime_over(None, &core);
        predecessor.set_identity_records(Arc::clone(&records), "stalled".to_string());
        let outcomes = roster_pass(&predecessor, &specs, None).await;
        assert!(
            outcomes
                .values()
                .all(|outcome| pass_binding(outcome).is_some()),
            "{outcomes:?}"
        );
    }
    // The journal pages the backlog reads fail from now on; the live lane
    // reads past them.
    core.journal_pages_fail_before
        .store(specs.len() as u64, Ordering::SeqCst);
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "stalled".to_string());
    runtime.settle_lifecycle_projection().await;
    for _ in 0..3 {
        assert!(
            !runtime.run_lifecycle_backlog_once().await,
            "the backlog lane fails"
        );
    }
    let status = runtime.lifecycle_projection_status();
    assert_eq!(
        status.state,
        crate::identity_first::LifecycleProjectionState::Stalled,
        "{status:?}"
    );
    assert_eq!(status.owed_events, specs.len() as u64, "{status:?}");
    assert!(
        status
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("journal")),
        "the status says what failed: {status:?}"
    );
}

/// The lifecycle effect failures `store` holds for `mob_id`, oldest first.
async fn failures_of(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    mob_id: &str,
) -> Vec<crate::runtime::LifecycleEffectFailure> {
    store
        .lifecycle_effect_failures(mob_id, 0, usize::MAX)
        .await
        .expect("read the failures")
}

/// A projection's start keeps the latest lifecycle effect failures the store
/// holds for the mob, at most a bound's worth, and removes the older ones: a
/// host whose hook fails every retirement leaves a bounded record, however
/// many identities retire.
///
/// RED before a start pruned them: every failure stayed, one durable row per
/// failed side effect, for good.
#[tokio::test]
async fn a_projection_s_start_keeps_only_the_latest_failures() {
    /// How many failures a start keeps per mob.
    const KEPT: usize = 1024;
    const OLDER: usize = 5;
    const FIRST_MS: u64 = 1_700_000_000_000;
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    for index in 0..KEPT + OLDER {
        records
            .record_lifecycle_effect_failure(&crate::runtime::LifecycleEffectFailure::new(
                "kept",
                "an-earlier-start",
                index as u64 + 1,
                format!("personal:failed-{index:04}"),
                0,
                crate::runtime::LifecycleEffectKind::AfterCreate,
                3,
                "timed out",
                FIRST_MS + index as u64,
            ))
            .await
            .expect("record a failure");
    }
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "kept".to_string());
    runtime.settle_lifecycle_projection().await;

    let kept = failures_of(&records, "kept").await;
    assert_eq!(kept.len(), KEPT, "a start keeps at most {KEPT}");
    assert!(
        kept.iter()
            .all(|failure| failure.recorded_at_ms >= FIRST_MS + OLDER as u64),
        "the oldest ones go"
    );
}

/// A declaration whose head read fails is refused, retryable, when the
/// stored projection cursor is of another incarnation of the mob (one
/// recreated since): that cursor's journal is gone, so the next preparation
/// starts at the new head, and a seat Core committed before it would never
/// be told. The next pass, once the head reads, seats the identity, and its
/// seat is told.
///
/// RED before the stored cursor's incarnation was checked: any stored cursor
/// let the declaration go ahead.
#[tokio::test(flavor = "multi_thread")]
async fn a_declaration_past_another_incarnation_s_cursor_is_refused_for_an_unread_head() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    // The cursor an earlier incarnation of the mob left.
    records
        .set_lifecycle_projection_cursor(&crate::runtime::LifecycleProjectionCursor::new(
            "recreated",
            "an-earlier-incarnation",
            7,
            1_700_000_000_000,
        ))
        .await
        .expect("store the cursor");
    core.journal_head_failures.store(1, Ordering::SeqCst);
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "recreated".to_string());
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    let Some(refused) = pass_refusal(&outcomes[&alice]) else {
        panic!(
            "a cursor of another incarnation makes no seat safe: {:?}",
            outcomes[&alice]
        );
    };
    // Whether the refusal reads retryable is checked last, once the rest of
    // the row has run.
    let retryable = (refused.clears_on_its_own(), format!("{refused:?}"));
    assert!(
        lock(&core.seat_calls).is_empty(),
        "nothing was asked of Core"
    );
    assert_eq!(core.apply_calls.load(Ordering::SeqCst), 0);

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_binding(&outcomes[&alice]).is_some(),
        "the next pass seats: {:?}",
        outcomes[&alice]
    );
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        customizer.told(),
        vec![(
            alice.clone(),
            core.session_of(&alice).expect("Core binds the seat")
        )],
        "the seat is told once"
    );
    assert!(retryable.0, "retryable: {}", retryable.1);
}

/// A predecessor over `core` and `records`, for the mob `mob_id`, that
/// unlists `identity` (Core holds it live) and stops inside its retirement
/// hook: the hook stays owed to the next runtime over the same state.
async fn stop_inside_an_owed_unlisted_hook(
    core: &Arc<SeatCore>,
    records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    mob_id: &str,
    identity: &AgentIdentity,
) {
    let predecessor = runtime_over(None, core);
    predecessor.set_identity_records(Arc::clone(records), mob_id.to_string());
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(identity)]));
    let context = IdentityFirstRuntimeContext::new(
        Arc::clone(&predecessor),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        None,
        None,
    );
    register_live(
        &predecessor,
        &core.core,
        spec(identity),
        0,
        SessionId::new(),
    )
    .await
    .expect("registered live");
    let (called, hook_called) = oneshot::channel();
    predecessor.set_retired_member_observer(Some(never_answering_hook(called)));
    assert!(roster.remove(identity));
    let _ = context.refresh_desired_topology().await;
    tokio::time::timeout(Duration::from_secs(10), hook_called)
        .await
        .expect("the unlisting reaches the hook")
        .expect("the hook says so");
    predecessor
        .stop_lifecycle_projection(tokio::time::Instant::now())
        .await;
}

/// A predecessor stopped inside the hook it owed an identity its roster no
/// longer listed, and this runtime's boot pass lists the identity again.
/// The settle the bootstrap waits for answers while that owed hook is still
/// held by the host: a boot never waits for a predecessor's backlog. The
/// relisted identity's `after_create` follows in the background, after the
/// owed hook, in journal order.
///
/// RED before the settle held such a page for the live task: the settle
/// waited for the backlog to run past the identity, so for the held hook.
#[tokio::test(flavor = "multi_thread")]
async fn a_boot_step_on_an_owed_identity_settles_without_waiting_for_the_backlog() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    stop_inside_an_owed_unlisted_hook(&core, &records, "unwaited", &alice).await;

    let order = Arc::new(StdMutex::new(Vec::new()));
    let runtime = runtime_over(None, &core);
    runtime.set_identity_records(Arc::clone(&records), "unwaited".to_string());
    let (release, released) = tokio::sync::watch::channel(false);
    let (called, hook_called) = oneshot::channel();
    runtime.set_retired_member_observer(Some(ordering_hook(&order, released, called)));
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
    let context = IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        Some(Arc::new(OrderedTold {
            order: Arc::clone(&order),
        }) as Arc<dyn AgentCustomizer>),
        None,
    );
    // The boot pass seats alice's next incarnation.
    let _ = context.refresh_desired_topology().await;
    tokio::time::timeout(Duration::from_secs(10), hook_called)
        .await
        .expect("the owed hook is called")
        .expect("the hook says so");

    tokio::time::timeout(
        Duration::from_secs(5),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the settle answers while the owed hook is held");
    assert!(
        lock(&order).is_empty(),
        "nothing of alice is told before the owed hook ran: {:?}",
        lock(&order)
    );

    release.send(true).expect("release the hook");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while lock(&order).len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "only {:?} happened",
            lock(&order)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        lock(&order).clone(),
        vec!["hook unlisted 0".to_string(), format!("told {alice}")],
        "the owed hook reaches the host first"
    );
}

/// A customizer that puts a system prompt in each build and records each
/// seat it is told of, with the system prompt the seat's context reports.
#[derive(Default)]
struct PromptedBuild {
    told: StdMutex<Vec<(AgentIdentity, Option<String>)>>,
}

impl PromptedBuild {
    fn told(&self) -> Vec<(AgentIdentity, Option<String>)> {
        lock(&self.told).clone()
    }
}

#[async_trait::async_trait]
impl AgentCustomizer for PromptedBuild {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        draft.system_prompt = Some(format!("built for {}", spec.identity));
        Ok(())
    }

    async fn after_create(
        &self,
        identity: &AgentIdentity,
        _session_id: &SessionId,
        context: &crate::mob_handle_runtime::SessionCreatedContext,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        lock(&self.told).push((identity.clone(), context.system_prompt.clone()));
        Ok(())
    }
}

/// One roster pass moves one identity onto a fresh session under a new role
/// and seats another. Core's declared apply realizes the move first, which
/// journals the moved identity's new seat, and seats the rest after it;
/// while Core still holds that seat, the pass holds both identities'
/// lifecycle locks. The projection that reaches the moved identity's seat
/// waits for its lock at most its deadline, and tells the seat the build the
/// pass composed for it.
///
/// RED before a seat's build was bound as soon as Core answered it: the
/// step bound every build only once all of it had answered, so the
/// projection told the seat a context derived from its spec, with no system
/// prompt.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_declaration_s_moved_seat_is_told_its_own_build_while_core_seats_the_rest() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let (reached, at_seat) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let core = Arc::new(SeatCore {
        sessions_in_memory: true,
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_millis(200), 1);
    let customizer = Arc::new(PromptedBuild::default());
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&bob), 0, SessionId::new())
        .await
        .expect("registered live");
    // Bob's seat at rest is told before the pass.
    runtime.settle_lifecycle_projection().await;
    let told_before = customizer.told().len();
    *lock(&core.seat_gate) = Some((reached, released));
    let mut reviewer = spec(&bob);
    reviewer.profile = meerkat_mob::ProfileName::from("reviewer");

    let pass = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let specs = vec![spec(&alice), reviewer];
        async move {
            roster_pass(&runtime, &specs, None)
                .await
                .into_iter()
                .map(|(identity, outcome)| {
                    (identity, pass_refusal(&outcome).map(ToString::to_string))
                })
                .collect::<Vec<_>>()
        }
    });
    tokio::time::timeout(Duration::from_secs(10), at_seat)
        .await
        .expect("Core seats alice once it moved bob")
        .expect("the gate says so");
    // Core journaled bob's move; the pass holds both locks while Core still
    // seats alice.
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the settle answers");
    let told = customizer.told().split_off(told_before);
    let bob_told = told
        .iter()
        .find(|(identity, _)| *identity == bob)
        .map(|(_, prompt)| prompt.clone());

    release.send(()).expect("release the seat");
    let outcomes = pass.await.expect("the pass task");
    assert!(
        outcomes.iter().all(|(_, refused)| refused.is_none()),
        "the pass seats alice and moves bob: {outcomes:?}"
    );
    assert_eq!(
        bob_told,
        Some(Some(format!("built for {bob}"))),
        "the moved seat is told its own build: {told:?}"
    );
}

/// A reset whose rotation Core carried out, answered with an error the
/// bridge raised after it (a wrapper's `InvalidInput`, here): Core's journal
/// holds the rotation's facts after the head the reset read before it asked
/// Core, so the reset keeps what it recorded, and the retirement hook hears
/// of the incarnation the rotation ended as a reset's.
///
/// RED before a step's outcome was read from Core's journal: an
/// `InvalidInput` answer read as "nothing of the rotation started", so the
/// reset took its record back, and the rotation reached the hook as one no
/// Meta verb asked for (`rotated`).
#[tokio::test]
async fn a_rotation_that_started_before_its_error_keeps_its_intent() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        answers_after_rotating: StdMutex::new(Some(BridgeError::InvalidInput(
            "the wrapper refused Core's answer".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    runtime
        .reset_tracked(&alice)
        .await
        .expect_err("the bridge answered the rotation with an error");
    assert_eq!(
        core.generation_of(&alice),
        Some(1),
        "Core carried the rotation out"
    );
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "reset", "{calls:?}");
}

/// A reset the bridge answered with an error before it asked Core (a `Mob`
/// error, which may come before or after Core started): no fact of the
/// identity's member follows the head the reset read before it asked, so
/// nothing of it reached Core, and the reset takes its record back. A host's
/// own rotation of the same incarnation then reaches the retirement hook as
/// what it is (`rotated`), never as a reset.
///
/// RED before a step's outcome was read from Core's journal: a `Mob` error
/// read as "the rotation may have started", so the reset's record stayed,
/// and the host's rotation reached the hook as a reset.
#[tokio::test]
async fn a_rotation_that_never_reached_core_takes_its_intent_back() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        refuse_before_core: StdMutex::new(Some(BridgeError::Mob(
            "the bridge gave up before it asked Core".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    runtime
        .reset_tracked(&alice)
        .await
        .expect_err("the bridge answered before it asked Core");
    // A host's own rotation of the incarnation the reset named.
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's rotation");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "rotated", "{calls:?}");
}

/// A reset whose rotation started in Core and failed before its end keeps
/// what it recorded, and so does its rotation record; a delete of the same
/// incarnation that Core then refuses before any of it started takes its
/// own record back and puts the reset's back. When Core finishes the reset's
/// rotation from its own record, the hook hears of the incarnation it ended
/// as a reset's.
#[tokio::test]
async fn a_delete_refused_behind_a_reset_in_flight_keeps_the_resets_effects() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        rotation_failure: StdMutex::new(Some(BridgeError::Mob(
            "the rotation's answer was lost".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    runtime
        .reset_tracked(&alice)
        .await
        .expect_err("the reset's rotation failed after it started");
    core.refuse_next_rotations.store(1, Ordering::SeqCst);
    runtime
        .delete_identity_tracked(&alice)
        .await
        .expect_err("Core refused the delete before any of it started");
    // Core finishes the rotation it started: the retirement ends, and the
    // next incarnation is seated, naming it.
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("Core finishes the reset's rotation");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "reset", "{calls:?}");
}

/// A reset whose rotation Core started and then failed keeps what it
/// recorded; the reset is asked again and Core re-drives the rotation it
/// started, journaling no new start. The retirement it ends is the
/// reset's.
///
/// RED before a rotation's record that replaces an earlier rotation's
/// record kept the earlier head: the record of the reset asked again kept
/// the head that call read, past the only start Core journaled, so the
/// projection read the retirement as a rotation no Meta verb asked for, and
/// the hook heard `rotated`.
#[tokio::test]
async fn a_retried_reset_core_re_drives_reaches_the_hook_as_reset() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        rotation_failure: StdMutex::new(Some(BridgeError::Mob(
            "the retirement ran past its bound".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    runtime
        .reset_tracked(&alice)
        .await
        .expect_err("the reset's rotation started and failed");
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset asked again re-drives the started rotation");
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "reset", "{calls:?}");
}

#[tokio::test]
async fn a_failed_scope_drop_is_recorded_once_and_preserves_the_other_retirement_effects() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_secs(5), 2);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let dir = tempfile::tempdir().expect("memory dir");
    let scopes = Arc::new(DroppedScopes {
        fail: true,
        ..Default::default()
    });
    let (memory, store) = memory_with_exit_interviews_over(
        dir.path(),
        &Arc::new(ReadSessions::default()),
        Some(scopes.clone()),
    );
    runtime.set_agent_memory(Some(memory)).await;
    runtime
        .delete_identity_tracked(&alice)
        .await
        .expect("deleted")
        .expect("live member");
    runtime.settle_lifecycle_projection().await;
    runtime.settle_lifecycle_projection().await;
    let failures = runtime
        .lifecycle_effect_failures(0, 16)
        .await
        .expect("read failures");
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(
        failures[0].effect,
        crate::runtime::LifecycleEffectKind::SessionScopeDrop
    );
    assert_eq!(failures[0].attempts, 2);
    assert_eq!(failures[0].session_id.as_ref(), Some(&session));
    assert_eq!(scopes.dropped(), [session.to_string(), session.to_string()]);
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        ["delete".to_owned()]
    );
    assert_eq!(heard_of(&seen, &alice), [("delete".to_owned(), 0)]);
}

/// The delete twin of [`a_retried_reset_core_re_drives_reaches_the_hook_as_reset`]:
/// the retirement Core ends for the delete asked again owes the delete's
/// side effects, the exit interview (`delete`) and the drop of the retired
/// session's semantic-memory scope, and reaches the hook as a delete.
///
/// RED before a rotation's record that replaces an earlier rotation's
/// record kept the earlier head: the retirement read as a rotation no Meta
/// verb asked for, so neither the exit interview nor the scope drop ran.
#[tokio::test]
async fn a_retried_delete_core_re_drives_owes_the_delete_s_side_effects() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        rotation_failure: StdMutex::new(Some(BridgeError::Mob(
            "the retirement ran past its bound".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let scopes = Arc::new(DroppedScopes::default());
    let (memory, store) = memory_with_exit_interviews_over(
        memory_dir.path(),
        &reads,
        Some(Arc::clone(&scopes) as Arc<dyn CompactionDiscardSource>),
    );
    runtime.set_agent_memory(Some(memory)).await;

    runtime
        .delete_identity_tracked(&alice)
        .await
        .expect_err("the delete's rotation started and failed");
    runtime
        .delete_identity_tracked(&alice)
        .await
        .expect("the delete asked again re-drives the started rotation")
        .expect("Core held an incarnation of alice's");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        vec!["delete".to_string()],
        "the delete's exit interview is queued"
    );
    assert_eq!(
        scopes.dropped(),
        vec![session.to_string()],
        "the scope of the session the delete ended is dropped"
    );
    assert_eq!(heard_of(&seen, &alice), vec![("delete".to_string(), 0)]);
}

/// The first-boot twin of
/// [`a_retried_reset_core_re_drives_reaches_the_hook_as_reset`]: Core holds
/// alice live on the retired session of her pending first-boot `Fresh` row,
/// and the roster pass that carries the row out asks Core for her fresh
/// life, a reset's rotation, which Core starts and then fails. The row stays
/// pending; the next pass asks for it again, and Core re-drives the rotation
/// it started, journaling no new start. The retirement it ends is the row's
/// reset.
///
/// RED before a rotation's record that replaces an earlier rotation's
/// record kept the earlier head: the next step's record kept the head that
/// step read, past the only start Core journaled, so the hook heard
/// `rotated`.
#[tokio::test]
async fn a_first_boot_fresh_row_core_re_drives_reaches_the_hook_as_reset() {
    let alice = identity("personal:alice");
    let retired_session = SessionId::new();
    let core = Arc::new(SeatCore {
        rotation_failure: StdMutex::new(Some(BridgeError::Mob(
            "the retirement ran past its bound".to_string(),
        ))),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let state_dir = tempfile::tempdir().expect("state dir");
    FirstBootManifest::write_new(
        state_dir.path(),
        vec![FirstBootRow::Fresh {
            identity: alice.clone(),
            retired_session: retired_session.clone(),
        }],
    )
    .expect("the manifest writes");
    let runtime = runtime_over(Some(state_dir.path()), &core);
    runtime.bind_lifecycle_projection(None);
    bind_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        0,
        Some(retired_session),
    )
    .expect("Core holds alice live");
    let seen = recording_hook(&runtime);

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_refusal(&outcomes[&alice]).is_some(),
        "the row's rotation started and failed: {:?}",
        outcomes[&alice]
    );
    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        matches!(pass_binding(&outcomes[&alice]), Some((true, _))),
        "the next pass re-drives the row's started rotation: {:?}",
        outcomes[&alice]
    );
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "reset", "{calls:?}");
}

/// The seat of an incarnation Core still holds is told `after_create`: the
/// projection reads whether the incarnation is Core's from Core's standing
/// of the identity's member, whatever Core's member history reads of it
/// (here a history that reads the member retired).
///
/// RED before a seat's currency was read from Core's standing: it was read
/// from the history's latest binding of the identity, so a history that
/// disagreed with Core's standing kept the seat untold.
#[tokio::test]
async fn a_seat_core_holds_is_told_whatever_core_s_member_history_reads() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    core.core.read_retired_in_history(&alice);
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;

    let outcomes = roster_pass(&runtime, &[spec(&alice)], None).await;
    assert!(
        pass_refusal(&outcomes[&alice]).is_none(),
        "the pass seats alice: {:?}",
        outcomes[&alice]
    );
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        customizer.told(),
        vec![(
            alice.clone(),
            core.session_of(&alice).expect("Core binds the seat")
        )],
        "the seat Core holds is told once"
    );
}

/// The roster stops listing an identity, and Core starts its member's
/// retirement, which fails before its end; then the roster lists the
/// identity again. Core's standing reads the incarnation retiring: Core
/// carried the unlisting out, so the pass that lists the identity again
/// keeps what the unlisting recorded, and once Core ends that retirement
/// the hook hears of the incarnation as unlisted.
///
/// RED before the take-back read Core's standing: Core still binding the
/// incarnation read as "Core never carried the unlisting out", so the pass
/// took it back, and the retirement Core then ended reached no hook.
#[tokio::test]
async fn a_relisted_identity_whose_unlisting_core_started_keeps_its_effects() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        retire_starts_then_fails: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let roster = Arc::new(MutableRosterProvider::new(vec![spec(&alice)]));
    let context = IdentityFirstRuntimeContext::new(
        Arc::clone(&runtime),
        Arc::clone(&roster) as Arc<dyn RosterProvider>,
        None,
        None,
        None,
    );
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);

    assert!(roster.remove(&alice));
    let _ = context.refresh_desired_topology().await;
    assert!(
        core.core
            .live_member(&alice)
            .expect("Core's members read")
            .is_some(),
        "Core started the member's retirement and has not ended it"
    );
    roster.upsert(spec(&alice));
    let _ = context.refresh_desired_topology().await;

    // Core ends the retirement it started.
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "unlisted", "{calls:?}");
}

/// The roster's unlisting of an identity records what it owes and Core
/// retires its member, and before the projection reaches that retirement a
/// reset gives the identity, which no member holds now, its fresh life (the
/// roster listed it again). The reset's record for the fresh life after the
/// incarnation Core had retired has a key of its own, apart from the
/// unlisting's, which the projection reads at that retirement: the hook
/// hears of the incarnation as unlisted, its session is distilled as the
/// unlisting's and again as the reset's, and both records are consumed.
/// Had the reset's record replaced the unlisting's, the hook would hear
/// nothing of the incarnation.
#[tokio::test]
async fn a_reset_before_the_projection_reads_an_unlisting_keeps_the_unlisting_s_effects() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(Arc::clone(&records), "unlisted-then-reset".to_string());
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, _tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;

    // The unlisting records what it owes, and Core retires the member; the
    // projection has not read the retirement yet.
    runtime
        .prepare_lifecycle_retirement(&alice, crate::runtime::LifecycleEffectVerb::Unlisted, None)
        .await
        .expect("the unlisting records what it owes")
        .expect("Core holds an incarnation of alice's");
    core.core.retire(&live);
    runtime
        .reset_tracked(&alice)
        .await
        .expect("the reset gives the identity its fresh life");

    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "unlisted", "{calls:?}");
    assert_eq!(
        reads.reads_of(&session),
        2,
        "the session is distilled as the unlisting's and as the reset's"
    );
    assert!(
        records
            .lifecycle_effect_intents("unlisted-then-reset")
            .await
            .expect("the intents read")
            .is_empty(),
        "both records are consumed"
    );
}

/// A host's legacy respawn of an identity's member, which Core journals as a
/// plain retirement and then a seat that names the incarnation it retired,
/// owes what a rotation no Meta verb asked for owes, even when Core's member
/// history keeps no binding of that incarnation any more (its session was
/// named again since, say): the retirement Core journaled before the seat
/// names its session and role, and the hook hears of it as `rotated`, with
/// that session.
///
/// RED before the projection read a respawn's retired incarnation from
/// Core's journal when the history keeps none: the miss read as a plain
/// seat, and the hook heard nothing.
#[tokio::test]
async fn a_respawn_whose_retired_incarnation_the_history_no_longer_keeps_still_owes_its_effects() {
    let alice = identity("personal:alice");
    let first = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, first.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    // The projection starts at the journal's head, after alice's seat.
    runtime.settle_lifecycle_projection().await;

    respawn_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's legacy respawn");
    core.core.forget_in_history(&alice, 0);
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "rotated", "{calls:?}");
    assert_eq!(calls[0].session_id.as_ref(), Some(&first), "{calls:?}");
}

/// The roster's unlisting of alice and a step of the same incarnation's
/// end, held: the unlisting records what it owes, Core retires her member,
/// and the projection runs the unlisting's side effects, its hook held.
/// Meanwhile `step` (a reset or a delete) gives alice, whom no member holds
/// now, her fresh life, recording what it owes for the incarnation Core
/// retired. Once the hook answers, both run.
async fn unlisting_held_while(
    step: &str,
) -> (
    Arc<IdentityRuntime>,
    AgentIdentity,
    SessionId,
    Arc<StdMutex<Vec<RetiredIdentityMember>>>,
    Arc<ReadSessions>,
    Arc<crate::SqliteAgentMemoryStore>,
    tempfile::TempDir,
) {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let seen = hook_held_on(&runtime, &alice, &gate);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, store) = memory_with_exit_interviews(memory_dir.path(), &reads);
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    runtime
        .prepare_lifecycle_retirement(&alice, crate::runtime::LifecycleEffectVerb::Unlisted, None)
        .await
        .expect("the unlisting records what it owes")
        .expect("Core holds an incarnation of alice's");
    core.core.retire(&live);
    let projecting = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.settle_lifecycle_projection().await }
    });
    hook_heard_of(&seen, &alice).await;
    // The exit interviews are keyed by the time their step was asked, to
    // the millisecond: the step is asked in a later one than the unlisting.
    tokio::time::sleep(Duration::from_millis(2)).await;
    match step {
        "reset" => {
            runtime
                .reset_tracked(&alice)
                .await
                .expect("the reset gives alice her fresh life");
        }
        _ => {
            runtime
                .delete_identity_tracked(&alice)
                .await
                .expect("the delete gives alice her fresh life")
                .expect("Core held an incarnation of alice's");
        }
    }
    gate.add_permits(64);
    projecting.await.expect("the projection's run");
    runtime.settle_lifecycle_projection().await;
    (runtime, alice, session, seen, reads, store, memory_dir)
}

/// The roster's unlisting of alice and a reset of her, unseated, while the
/// unlisting's side effects run ([`unlisting_held_while`]): both run. The
/// hook hears of the incarnation once, as unlisted, and the session it left
/// is distilled twice, as the unlisting's and, at the fresh life's seat,
/// as the reset's.
///
/// RED before the fresh life's record had a key of its own: the reset's
/// record took the unlisting's key, and the projection's removal of the
/// unlisting's record, once its side effects ran, removed the reset's too,
/// so the fresh life's seat found nothing owed.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_while_an_unlisting_s_effects_run_keeps_both_effects() {
    let (_runtime, alice, session, seen, reads, _store, _memory_dir) =
        unlisting_held_while("reset").await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("unlisted".to_string(), 0)],
        "the hook hears of the incarnation once, as unlisted"
    );
    assert_eq!(
        reads.reads_of(&session),
        2,
        "the session is distilled as the unlisting's and as the reset's"
    );
}

/// The delete twin of [`a_reset_while_an_unlisting_s_effects_run_keeps_both_effects`]:
/// the unlisting's exit interview (`retire`) and the delete's (`delete`)
/// are both queued.
///
/// RED before the fresh life's record had a key of its own: the delete's
/// record was removed with the unlisting's, so its exit interview was never
/// queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_delete_while_an_unlisting_s_effects_run_keeps_both_effects() {
    let (_runtime, alice, _session, seen, _reads, store, _memory_dir) =
        unlisting_held_while("delete").await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("unlisted".to_string(), 0)],
        "the hook hears of the incarnation once, as unlisted"
    );
    let mut interviews = exit_interviews_of(&store, &alice).await;
    interviews.sort();
    assert_eq!(
        interviews,
        vec!["delete".to_string(), "retire".to_string()],
        "the unlisting's exit interview and the delete's are both queued"
    );
}

/// A host's rotation of alice's member is in flight when a delete of alice
/// asks Core for its own rotation: Core refuses it, typed, and the host's
/// rotation ends while the delete waits for that answer. Nothing of the
/// delete reached Core, so it keeps nothing: its records are taken back,
/// and the host's rotation reaches the hook as what it is (`rotated`), never
/// as a delete.
///
/// RED before a step's reach counted only the fact the step itself writes
/// first: any fact of the member after the head the delete read (here, the
/// end of the host's rotation) kept the delete's records.
#[tokio::test(flavor = "multi_thread")]
async fn a_delete_core_refuses_while_a_host_rotation_ends_keeps_nothing() {
    let alice = identity("personal:alice");
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        rotate_gate: StdMutex::new(Some((reached_tx, release_rx))),
        refuse_next_rotations: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    runtime.settle_lifecycle_projection().await;
    // A host's rotation of alice's member starts.
    core.core
        .start_retirement(&live, Some(meerkat_mob::RotationTarget::FreshSession));

    let deleting = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let alice = alice.clone();
        async move { runtime.delete_identity(&alice).await }
    });
    reached_rx.await.expect("the delete reaches Core");
    // The host's rotation ends while Core answers the delete.
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's rotation ends");
    release_tx.send(()).expect("release the delete's rotation");
    let refused = deleting.await.expect("the delete's task");
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "{refused:?}"
    );
    assert!(
        !rotation_records(&runtime).await.contains_key(&alice),
        "the refused delete keeps no rotation record"
    );
    runtime.settle_lifecycle_projection().await;
    let calls = lock(&seen).clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].generation, 0);
    assert_eq!(calls[0].cause.as_str(), "rotated", "{calls:?}");
}

/// What the retirement hook hears of a host's rotation of alice's member
/// that ends while `step` waits for Core's answer to its own rotation,
/// which Core then refuses, when a run of the lifecycle projection reaches
/// the end of the host's rotation in between: while the refused step still
/// holds its record. `step` is a reset, a delete, or a roster pass that
/// moves alice to another role (her session lives in memory only). The run
/// waits for alice's lifecycle lock, which the step holds until Core
/// answers, at most a side effect's deadline, kept short here.
async fn heard_of_a_host_rotation_a_refused_step_raced(step: &str) -> Vec<RetiredIdentityMember> {
    let alice = identity("personal:alice");
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        rotate_gate: StdMutex::new(Some((reached_tx, release_rx))),
        refuse_next_rotations: AtomicUsize::new(1),
        sessions_in_memory: step == "role_move",
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_millis(200), 1);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    runtime.settle_lifecycle_projection().await;
    // A host's rotation of alice's member starts.
    core.core
        .start_retirement(&live, Some(meerkat_mob::RotationTarget::FreshSession));

    let stepping = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let alice = alice.clone();
        let step = step.to_string();
        async move { step_of_alice(&runtime, &alice, &step).await }
    });
    reached_rx.await.expect("the step reaches Core");
    // The host's rotation ends while Core answers the step.
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's rotation ends");
    // A run of the projection reaches the end of the host's rotation while
    // the step still holds its record.
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the projection's run answers");
    release_tx.send(()).expect("release the step's rotation");
    let refused = stepping.await.expect("the step's task");
    assert!(
        matches!(
            refused.as_ref().map_err(AsRef::as_ref),
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "Core refused the {step}: {refused:?}"
    );
    runtime.settle_lifecycle_projection().await;
    lock(&seen).clone()
}

/// `step` of alice: a reset, a delete, or a roster pass that moves her to
/// the role `reviewer`. Its typed refusal, if Core refused it.
async fn step_of_alice(
    runtime: &IdentityRuntime,
    alice: &AgentIdentity,
    step: &str,
) -> Result<(), Arc<IdentityRuntimeError>> {
    match step {
        "reset" => runtime.reset(alice).await.map(|_| ()).map_err(Arc::new),
        "delete" => runtime
            .delete_identity(alice)
            .await
            .map(|_| ())
            .map_err(Arc::new),
        _ => {
            let mut reviewer = spec(alice);
            reviewer.profile = meerkat_mob::ProfileName::from("reviewer");
            match roster_pass(runtime, std::slice::from_ref(&reviewer), None)
                .await
                .remove(alice)
                .expect("the pass answers alice")
            {
                crate::identity_first::orchestrator::RestoreOutcome::Refused(error) => Err(error),
                _ => Ok(()),
            }
        }
    }
}

/// A host's rotation of alice's member ends while a delete of alice waits
/// for Core's answer to its own rotation, which Core refuses, and a run of
/// the lifecycle projection reaches the end of the host's rotation before
/// the delete takes its record back: the hook hears the host's rotation as
/// what it is (`rotated`), never as a delete.
///
/// RED before a rotation's record claimed only the retirement whose start
/// Core journaled after the head its step read: the record claimed any
/// retirement of its incarnation a run of the projection read while the
/// record stood, so the run heard the host's rotation as a delete.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_rotation_a_refused_delete_raced_reaches_the_hook_as_rotated() {
    let heard = heard_of_a_host_rotation_a_refused_step_raced("delete").await;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].generation, 0);
    assert_eq!(heard[0].cause.as_str(), "rotated", "{heard:?}");
}

/// The reset twin of
/// [`a_host_rotation_a_refused_delete_raced_reaches_the_hook_as_rotated`].
///
/// RED before a rotation's record claimed only the retirement whose start
/// Core journaled after the head its step read: the run heard the host's
/// rotation as a reset.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_rotation_a_refused_reset_raced_reaches_the_hook_as_rotated() {
    let heard = heard_of_a_host_rotation_a_refused_step_raced("reset").await;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].generation, 0);
    assert_eq!(heard[0].cause.as_str(), "rotated", "{heard:?}");
}

/// The role move twin of
/// [`a_host_rotation_a_refused_delete_raced_reaches_the_hook_as_rotated`]:
/// a roster pass moves alice to another role, and the host's rotation keeps
/// her role.
///
/// RED before a rotation's record claimed only the retirement whose start
/// Core journaled after the head its step read: the run heard the host's
/// rotation as a role move.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_rotation_a_refused_role_move_raced_reaches_the_hook_as_rotated() {
    let heard = heard_of_a_host_rotation_a_refused_step_raced("role_move").await;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0].generation, 0);
    assert_eq!(heard[0].cause.as_str(), "rotated", "{heard:?}");
}

/// What the retirement hook hears of `step`'s own rotation of alice's member
/// when a run of the lifecycle projection reaches its end while the step
/// still waits for Core's answer: Core carried the rotation out and holds
/// its answer. `step` is a reset, a delete, or a roster pass that moves
/// alice to another role (her session lives in memory only), as in
/// [`heard_of_a_host_rotation_a_refused_step_raced`]; the run waits for
/// alice's lifecycle lock, which the step holds until Core answers, at most
/// a side effect's deadline, kept short here.
async fn heard_of_a_step_s_rotation_read_before_it_answered(
    step: &str,
) -> Vec<RetiredIdentityMember> {
    let alice = identity("personal:alice");
    let (rotated_tx, rotated_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        rotated_gate: StdMutex::new(Some((rotated_tx, release_rx))),
        sessions_in_memory: step == "role_move",
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    runtime.set_lifecycle_effect_limits(Duration::from_millis(200), 1);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    runtime.settle_lifecycle_projection().await;

    let stepping = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let alice = alice.clone();
        let step = step.to_string();
        async move { step_of_alice(&runtime, &alice, &step).await }
    });
    rotated_rx
        .await
        .expect("Core carries the step's rotation out");
    // A run of the projection reaches the end of the step's rotation while
    // the step still waits for Core's answer.
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.settle_lifecycle_projection(),
    )
    .await
    .expect("the projection's run answers");
    release_tx.send(()).expect("release Core's answer");
    let answered = stepping.await.expect("the step's task");
    assert!(answered.is_ok(), "the {step} answers: {answered:?}");
    runtime.settle_lifecycle_projection().await;
    lock(&seen).clone()
}

/// A reset, a delete and a role move of alice, each read by a run of the
/// lifecycle projection after Core carried its rotation out and while the
/// step still waits for Core's answer: Core journaled the start of the
/// incarnation's retirement after the head the step read, so the step's
/// record answers the retirement, and the hook hears the step's own cause.
/// The positive twin, in the same harness, of
/// [`a_host_rotation_a_refused_delete_raced_reaches_the_hook_as_rotated`]
/// and its reset and role move twins.
#[tokio::test(flavor = "multi_thread")]
async fn a_step_s_own_rotation_read_before_it_answered_reaches_the_hook_as_the_step_s() {
    // The role_move leg does not discriminate: Core's facts give role_move either way.
    for step in ["reset", "delete", "role_move"] {
        let heard = heard_of_a_step_s_rotation_read_before_it_answered(step).await;
        assert_eq!(heard.len(), 1, "{step}: {heard:?}");
        assert_eq!(heard[0].generation, 0, "{step}");
        assert_eq!(heard[0].cause.as_str(), step, "{heard:?}");
    }
}

/// A host customizer that, while it builds `identity`'s draft, has Core
/// seat the identity's fresh life after the incarnation Core retired, as a
/// host's own step that ran meanwhile would, once.
struct SeatsAFreshLifeWhileBuilding {
    core: Arc<SeatCore>,
    identity: AgentIdentity,
    seated: AtomicBool,
}

#[async_trait::async_trait]
impl AgentCustomizer for SeatsAFreshLifeWhileBuilding {
    async fn customize_build(
        &self,
        context: &AgentBuildContext,
        spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if context.identity == self.identity && !self.seated.swap(true, Ordering::SeqCst) {
            rotate_live(
                &self.core.core,
                &self.identity,
                &spec.profile,
                1,
                Some(SessionId::new()),
            )
            .expect("Core seats the fresh life");
        }
        Ok(())
    }
}

/// Core retired alice's incarnation 0, and a delete of alice reads it
/// retired. While the delete builds her fresh life, a host's own fresh life
/// of alice after that incarnation is seated. The delete reads Core's
/// binding of alice again once it read the head of Core's journal, finds
/// that it changed, and is refused, retryable, with nothing recorded and
/// nothing asked of Core: the host's fresh life owes nothing of a delete.
/// The delete asked again reads the host's fresh life, Core rotates it, and
/// its retirement owes the delete's side effects: the drop of its session's
/// semantic-memory scope, the exit interview (`delete`) and the retirement
/// hook (`delete`).
///
/// RED before the delete read Core's binding again after the head: the
/// delete went ahead with the binding it read before its build, and Core
/// rotated the host's fresh life for it, with no record of the delete keyed
/// by that incarnation.
#[tokio::test]
async fn a_host_fresh_life_a_refused_delete_raced_owes_no_delete() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(Arc::clone(&records), "fresh-life-raced".to_string());
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let scopes = Arc::new(DroppedScopes::default());
    let (memory, store) = memory_with_exit_interviews_over(
        memory_dir.path(),
        &reads,
        Some(Arc::clone(&scopes) as Arc<dyn CompactionDiscardSource>),
    );
    runtime.set_agent_memory(Some(memory)).await;
    // Core retires alice's incarnation 0 (a host's own retirement).
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    runtime
        .set_agent_customizer(Some(Arc::new(SeatsAFreshLifeWhileBuilding {
            core: Arc::clone(&core),
            identity: alice.clone(),
            seated: AtomicBool::new(false),
        }) as Arc<dyn AgentCustomizer>))
        .await;

    let refused = runtime.delete_identity(&alice).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "the delete is refused, retryable: {refused:?}"
    );
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        0,
        "Core was asked nothing"
    );
    assert!(
        records
            .lifecycle_effect_intents("fresh-life-raced")
            .await
            .expect("the intents read")
            .is_empty(),
        "the refused delete recorded nothing it owes"
    );
    assert!(
        !rotation_records(&runtime).await.contains_key(&alice),
        "the refused delete recorded no rotation"
    );
    let fresh = core
        .session_of(&alice)
        .expect("Core seated the host's fresh life");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        Vec::<String>::new(),
        "nobody deleted alice"
    );

    runtime
        .delete_identity(&alice)
        .await
        .expect("the delete asked again goes ahead")
        .expect("Core holds an incarnation of alice's");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        vec!["delete".to_string()],
        "the delete's exit interview is queued"
    );
    assert_eq!(
        scopes.dropped(),
        vec![fresh.to_string()],
        "the scope of the session the delete ended is dropped"
    );
    assert_eq!(heard_of(&seen, &alice), vec![("delete".to_string(), 1)]);
}

/// A host's own rotation of alice's live incarnation 0 ends while a
/// delete of alice builds her fresh life. The delete reads Core's binding
/// of alice again once it read the head of Core's journal, finds
/// incarnation 1 seated, and is refused, retryable, with nothing asked of
/// Core; the host's rotation reaches the hook as `rotated`. The delete
/// asked again rotates incarnation 1 and owes the delete's side effects.
///
/// RED before the delete read Core's binding again after the head: Core
/// rotated incarnation 1 for the delete, and the delete answered. Both reads
/// see a live incarnation, so only the comparison of their generations
/// refuses it.
#[tokio::test]
async fn a_host_rotation_while_a_delete_builds_refuses_the_delete_retryably() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, store) = memory_with_exit_interviews(memory_dir.path(), &reads);
    runtime.set_agent_memory(Some(memory)).await;
    // The projection starts at the journal's head, after alice's seat, so
    // it reads the host's rotation.
    runtime.settle_lifecycle_projection().await;
    runtime
        .set_agent_customizer(Some(Arc::new(SeatsAFreshLifeWhileBuilding {
            core: Arc::clone(&core),
            identity: alice.clone(),
            seated: AtomicBool::new(false),
        }) as Arc<dyn AgentCustomizer>))
        .await;

    let refused = runtime.delete_identity(&alice).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityWakeRetryable { .. })
        ),
        "the delete is refused, retryable: {refused:?}"
    );
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        0,
        "Core was asked nothing"
    );
    runtime
        .delete_identity(&alice)
        .await
        .expect("the delete asked again goes ahead")
        .expect("Core holds an incarnation of alice's");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("rotated".to_string(), 0), ("delete".to_string(), 1)]
    );
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        vec!["delete".to_string()]
    );
}

/// Core retired alice's incarnation 0, and a delete read it retired; a
/// host's own fresh life after that incarnation was seated, and the delete
/// recorded what it owes with a head of Core's journal past that seat, as
/// a build without the second read of Core's binding leaves it when it
/// stops before Core answers. The host's seat lies at or before the
/// record's head, so it is not the delete's: the session incarnation 0
/// left owes nothing of a delete.
///
/// RED without the fresh life's gate in the projection, and before the
/// projection read a rotation's record by its head: the record claimed the
/// host's seat, so a delete's exit interview was queued.
#[tokio::test]
async fn a_fresh_life_seated_at_or_before_a_record_s_head_owes_it_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, store) = memory_with_exit_interviews(memory_dir.path(), &reads);
    runtime.set_agent_memory(Some(memory)).await;
    // Core retires alice's incarnation 0 (a host's own retirement).
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    // The delete reads the retired incarnation 0, a host's own fresh
    // life after it is seated, and the delete reads the head past it.
    let read = core
        .core
        .last_member_binding(&alice)
        .expect("Core's history reads");
    rotate_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's fresh life");
    let head = core.core.journal_head().expect("the head reads").cursor;
    runtime
        .prepare_lifecycle_retirement_of(
            &alice,
            read,
            crate::runtime::LifecycleEffectVerb::Delete,
            Some(head),
        )
        .await
        .expect("the record writes")
        .expect("incarnation 0 is the identity's");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        exit_interviews_of(&store, &alice).await,
        Vec::<String>::new(),
        "the host's fresh life owes nothing of a delete"
    );
}

/// A reset whose read of the head of Core's journal fails, while the
/// projection reads Core's journal, is refused before Core is asked for
/// anything, retryable: with no head, a failure of its rotation could not
/// tell whether any of it reached Core.
///
/// RED before such a step was refused: it asked Core with no head.
#[tokio::test]
async fn a_reset_whose_journal_head_does_not_read_asks_core_nothing() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    runtime.settle_lifecycle_projection().await;
    core.journal_head_failures.store(1, Ordering::SeqCst);

    let refused = runtime.reset(&alice).await;
    assert!(
        matches!(
            refused,
            Err(IdentityRuntimeError::IdentityHistoryUnavailable { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(
        core.rotation_calls.load(Ordering::SeqCst),
        0,
        "Core was asked nothing"
    );
    assert!(
        rotation_records(&runtime).await.is_empty(),
        "the refused reset left no record"
    );
}

/// A reset refused for its member route over a bridge whose journal does
/// not read keeps what it recorded (nothing tells it that none of the
/// rotation reached Core), so its answer says so: the rotation may have
/// started, and Core finishes it. It never answers the refusal as final.
///
/// RED before a kept step's answer said what Meta does with the records:
/// the refusal still answered "was not started", final.
#[tokio::test]
async fn a_refusal_whose_records_are_kept_says_the_rotation_may_have_started() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        route_refused: vec![alice.clone()],
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_all(&runtime, &[kickoff_spec(&alice)]).await;

    let answered = runtime.reset(&alice).await;
    let Err(IdentityRuntimeError::Internal(detail)) = &answered else {
        panic!("the kept reset answers that it may have started: {answered:?}");
    };
    assert!(detail.contains("may have started"), "{detail}");
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "the reset's rotation record stays written"
    );
}

/// The roster's unlisting of alice records what it owes, and a host's
/// legacy respawn of the same incarnation wins the race: Core retires the
/// incarnation and seats the next one, naming it. That retirement is the
/// unlisting's: the hook hears of the incarnation once, as unlisted, and
/// its session is distilled once; the respawn's seat owes nothing more.
///
/// RED before the respawn's seat deferred to a Meta record naming the
/// incarnation it follows: it owed a rotation's side effects as well, so
/// the hook heard of the incarnation twice and its session was distilled
/// twice.
#[tokio::test]
async fn a_roster_unlisting_racing_a_host_respawn_owes_one_hook_and_one_distillation() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, _tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    runtime
        .prepare_lifecycle_retirement(&alice, crate::runtime::LifecycleEffectVerb::Unlisted, None)
        .await
        .expect("the unlisting records what it owes")
        .expect("Core holds an incarnation of alice's");
    respawn_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the host's legacy respawn");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("unlisted".to_string(), 0)],
        "the hook hears of the incarnation once, as unlisted"
    );
    assert_eq!(
        reads.reads_of(&session),
        1,
        "the session the incarnation left is distilled once"
    );
}

/// The roster's unlisting of alice records what it owes, and a host's
/// legacy respawn of the same incarnation wins the race, its two steps on
/// two pages: Core retires the incarnation, the projection runs the
/// unlisting's side effects and removes its record, and only then does Core
/// seat the next incarnation, naming the retired one. The hook still hears
/// of the incarnation once, as unlisted, and its session is distilled once:
/// the respawn's seat defers to the record its retirement read.
///
/// RED before the respawn's seat deferred to the Meta record its
/// retirement read: the record was gone by the seat's page, so the seat
/// owed a rotation's side effects as well, and the hook heard `rotated`
/// after `unlisted`.
#[tokio::test]
async fn a_roster_unlisting_racing_a_host_respawn_across_pages_owes_one_hook() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, _tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    runtime
        .prepare_lifecycle_retirement(&alice, crate::runtime::LifecycleEffectVerb::Unlisted, None)
        .await
        .expect("the unlisting records what it owes")
        .expect("Core holds an incarnation of alice's");
    // The respawn's first step, and the page that holds it.
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("unlisted".to_string(), 0)],
        "the retirement is the unlisting's"
    );
    // The respawn's second step, on a page of its own.
    respawn_seat_live(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the respawn's seat");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        heard_of(&seen, &alice),
        vec![("unlisted".to_string(), 0)],
        "the hook hears of the incarnation once, as unlisted"
    );
    assert_eq!(
        reads.reads_of(&session),
        1,
        "the session the incarnation left is distilled once"
    );
}

/// Core seats alice and then retires her member, both on one page of its
/// journal, while Core's standing still shows the seat (the state Core's
/// actor last published trails its journal). The seat is not told
/// `after_create`: the page that holds it holds its end.
///
/// RED before the page's own facts were read for a seat's end: standing
/// showed the incarnation, so the seat was told after its end.
#[tokio::test]
async fn a_seat_whose_end_is_on_its_page_is_not_told_while_standing_trails() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    runtime.settle_lifecycle_projection().await;

    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    core.core.pin_standing(&alice, MemberStanding::seated(0));
    core.core.retire(&live);
    runtime.settle_lifecycle_projection().await;
    assert!(
        customizer.told().is_empty(),
        "the seat is not told after its end: {:?}",
        customizer.told()
    );
}

/// Core seats alice and bob while its standing still shows neither (its
/// actor has not published the state that shows the seats yet), and
/// retires bob later, past the page that holds the seats. Alice's seat is
/// told `after_create`: Core's journal holds no end of it. Bob's is not:
/// the journal after the page ends it.
#[tokio::test]
async fn a_seat_standing_does_not_show_yet_is_told_unless_the_journal_ends_it() {
    let alice = identity("personal:alice");
    let bob = identity("personal:bob");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    runtime.settle_lifecycle_projection().await;

    let alice_session = SessionId::new();
    register_live(&runtime, &core.core, spec(&alice), 0, alice_session.clone())
        .await
        .expect("alice registered live");
    let bob_live = register_live(&runtime, &core.core, spec(&bob), 0, SessionId::new())
        .await
        .expect("bob registered live");
    // A busy journal: bob's end lies past the page that holds the seats.
    core.core
        .journal_others(meerkat_mob::IDENTITY_ENTRY_PAGE_MAX);
    core.core.retire(&bob_live);
    core.core.pin_standing(&alice, MemberStanding::unseated());
    core.core.pin_standing(&bob, MemberStanding::unseated());
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        customizer.told(),
        vec![(alice.clone(), alice_session)],
        "the seat whose end Core journaled is not told"
    );
}

/// A reset gives alice, whose incarnation Core had retired, her fresh
/// life, and Core compensates the fresh life's spawn: its seat is
/// journaled, then closed by a retirement that records no facts. The
/// fresh life's seat still owes the reset's memory side effects of the
/// session the retired incarnation left, once; it is told no
/// `after_create`, the compensation owes nothing, and no hook hears of
/// either.
#[tokio::test]
async fn a_compensated_fresh_life_owes_its_predecessor_once_and_tells_nothing() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        compensate_next_rotations: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    let seen = recording_hook(&runtime);
    let customizer = ToldSeats::answering();
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let reads = Arc::new(ReadSessions::default());
    let (memory, _tracker) = memory_reading(memory_dir.path(), Arc::clone(&reads));
    runtime.set_agent_memory(Some(memory)).await;
    runtime.settle_lifecycle_projection().await;

    core.core.retire(&live);
    runtime
        .reset(&alice)
        .await
        .expect_err("Core compensated the fresh life's spawn");
    runtime.settle_lifecycle_projection().await;
    assert_eq!(
        reads.reads_of(&session),
        1,
        "the reset's distillation of the session the retired incarnation left, once"
    );
    assert!(
        customizer.told().is_empty(),
        "the compensated seat is not told: {:?}",
        customizer.told()
    );
    assert!(lock(&seen).is_empty(), "{:?}", lock(&seen));
}

/// A legacy respawn's seat whose retired incarnation Core's member history
/// no longer keeps, in a journal that holds that incarnation's seat but no
/// retirement of it before the respawn's seat (which Core's journal rules
/// out). The projection does not read back past that seat: the page fails
/// with that, so the projection reads stalled with it, and the seat never
/// reads as a plain one.
///
/// RED before the backward read stopped at the incarnation's own seat: it
/// read on to the journal's start, and its failure named no seat.
#[tokio::test]
async fn a_respawn_with_no_retirement_since_its_predecessor_s_seat_stalls_there() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let seen = recording_hook(&runtime);
    runtime.settle_lifecycle_projection().await;

    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    respawn_live_unretired(
        &core.core,
        &alice,
        &spec(&alice).profile,
        1,
        Some(SessionId::new()),
    )
    .expect("the respawn's seat");
    core.core.forget_in_history(&alice, 0);
    for _ in 0..3 {
        runtime.settle_lifecycle_projection().await;
    }
    let status = runtime.lifecycle_projection_status();
    assert_eq!(
        status.state,
        crate::identity_first::LifecycleProjectionState::Stalled,
        "{status:?}"
    );
    assert!(
        status
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("between its seat")),
        "the failure names the incarnation's own seat: {status:?}"
    );
    assert!(lock(&seen).is_empty(), "{:?}", lock(&seen));
}

/// A roster pass lists alice again while a step of hers holds her
/// lifecycle lock past a side effect's deadline (a reset whose customizer
/// build is stuck, say). The pass's take-back of her unlisting does not
/// wait for the lock: it skips her, and her unlisting stays recorded. Once
/// the step answered, the next pass takes the unlisting back.
///
/// RED before the take-back's wait was bounded: the pass waited for the
/// lock for as long as the step held it.
#[tokio::test]
async fn a_roster_pass_does_not_wait_for_a_relisted_identity_s_held_lock() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore::default());
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(Arc::clone(&records), "relisted-held".to_string());
    runtime.bind_lifecycle_projection(None);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    runtime.settle_lifecycle_projection().await;
    runtime.set_lifecycle_effect_limits(Duration::from_millis(200), 1);
    runtime
        .prepare_lifecycle_retirement(&alice, crate::runtime::LifecycleEffectVerb::Unlisted, None)
        .await
        .expect("the unlisting records what it owes")
        .expect("Core holds an incarnation of alice's");
    let unlisting = crate::runtime::LifecycleIntentKey::new(alice.as_str(), 0);

    let held = runtime.lifecycle_lock_for(&alice).await.lock_owned().await;
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.take_back_relisted_unlistings(&[spec(&alice)]),
    )
    .await
    .expect("the pass does not wait for a held lock past a side effect's deadline");
    assert!(
        records
            .lifecycle_effect_intent("relisted-held", &unlisting)
            .await
            .expect("the record reads")
            .is_some(),
        "the unlisting stays recorded for a later pass"
    );
    drop(held);
    runtime.take_back_relisted_unlistings(&[spec(&alice)]).await;
    assert!(
        records
            .lifecycle_effect_intent("relisted-held", &unlisting)
            .await
            .expect("the record reads")
            .is_none(),
        "the next pass takes the unlisting back"
    );
}

/// A reset reads alice's incarnation live, and a host's retirement of it
/// ends before the reset's rotation reaches Core: Core seats her fresh life
/// after that incarnation instead of starting its retirement, and the
/// rotation then fails (Core compensates the spawn). The fresh life's seat
/// says the rotation reached Core, so the reset keeps what it recorded and
/// answers that the rotation may have started.
///
/// RED before a step that read the incarnation live took the fresh life's
/// seat after it for its reach: the reset took its records back and
/// answered that nothing was started, although Core had seated.
#[tokio::test]
async fn a_reset_whose_incarnation_a_host_retired_first_keeps_what_it_recorded() {
    let alice = identity("personal:alice");
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let core = Arc::new(SeatCore {
        rotate_gate: StdMutex::new(Some((reached_tx, release_rx))),
        compensate_next_rotations: AtomicUsize::new(1),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    let runtime = runtime_over(None, &core);
    runtime.bind_lifecycle_projection(None);
    let live = register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    runtime.settle_lifecycle_projection().await;

    let resetting = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        let alice = alice.clone();
        async move { runtime.reset(&alice).await }
    });
    reached_rx.await.expect("the reset reaches Core");
    // A host's retirement of the incarnation the reset read live ends first.
    core.core.retire(&live);
    release_tx.send(()).expect("release the reset's rotation");
    let answered = resetting.await.expect("the reset's task");
    let Err(IdentityRuntimeError::Internal(detail)) = &answered else {
        panic!("the reset answers that its rotation may have started: {answered:?}");
    };
    assert!(detail.contains("may have started"), "{detail}");
    assert!(
        rotation_records(&runtime).await.contains_key(&alice),
        "the reset's rotation record stays written"
    );
}

/// Source guard: the lifecycle projection and the verbs decide no
/// lifecycle fact Core's journal carries. No retirement and seat are paired
/// by their positions in the journal (`rotation_successor`, a retirement
/// held back at the end of a full page with `split_last`), no rotation's
/// cause is read from Core's member history (`RotationFacts`), no step's
/// outcome from the bridge's error (`nothing_of_the_rotation_started`), and
/// no reset or delete runs the side effects of an incarnation Core had
/// already retired in its own process (`spawn_lifecycle_side_task`, an
/// inline scope drop or exit interview): each comes from the journal's facts.
#[test]
fn the_identity_runtime_decides_no_fact_core_s_journal_carries() {
    let sources = [
        (
            "identity_first/runtime/lifecycle_projection.rs",
            include_str!("lifecycle_projection.rs"),
        ),
        ("identity_first/runtime.rs", include_str!("../runtime.rs")),
        (
            "identity_first/runtime/declare.rs",
            include_str!("declare.rs"),
        ),
    ];
    for (file, source) in sources {
        let production = production_code(source);
        assert!(
            !production.trim().is_empty(),
            "{file}: no production code was read"
        );
        for needle in [
            "rotation_successor",
            "split_last",
            "RotationFacts",
            "nothing_of_the_rotation_started",
            "spawn_lifecycle_side_task",
        ] {
            assert!(
                !production.contains(needle),
                "{file} names `{needle}`: the fact it decides is Core's journal's"
            );
        }
    }
    let verbs = production_code(include_str!("../runtime.rs"));
    for needle in ["drop_orphaned_session_scope", "note_identity_retired"] {
        assert!(
            !verbs.contains(needle),
            "identity_first/runtime.rs names `{needle}`: a retirement's memory side effects \
             are the lifecycle projection's"
        );
    }
}

/// Source guard: the label or marker a member's binding carries is read for
/// the identity's membership in an allowlisted set of places only, which
/// empties once membership is read from Core's identity entry fact. The
/// lifecycle projection reads Core's member history once per page, inside
/// its membership helper (`page_members`), and asks
/// `binding_spawned_for_identity` there and in a verb's preparation only.
#[test]
fn membership_is_read_from_a_binding_s_label_only_where_allowed() {
    let lifecycle = production_code(include_str!("lifecycle_projection.rs"));
    assert_eq!(
        lifecycle.matches(".member_binding_history()").count(),
        1,
        "the lifecycle projection reads Core's member history in one place"
    );
    assert!(
        item_body(&lifecycle, "fn page_members(").contains(".member_binding_history()"),
        "the lifecycle projection reads Core's member history in its membership helper"
    );
    // The label and marker reads that membership is made of are asked
    // through `binding_spawned_for_identity` only, never inlined.
    for inlined in [
        "durable_identity_label(",
        "binding_carries_identity_marker(",
    ] {
        assert!(
            !lifecycle.contains(inlined),
            "the lifecycle projection reads membership inline (`{inlined}`)"
        );
    }
    let callers = [
        (
            "identity_first/runtime/lifecycle_projection.rs",
            lifecycle,
            2,
        ),
        (
            "identity_first/runtime.rs",
            production_code(include_str!("../runtime.rs")),
            2,
        ),
        (
            "identity_first/runtime/declare.rs",
            production_code(include_str!("declare.rs")),
            // A candidate launch's deferral (`candidate_deferral`), and the
            // declaration's settle of the compaction projections the
            // sessions it ends owe (`settle_owed_compactions_of_declaration`),
            // which settles only the identity's own member.
            2,
        ),
        (
            "identity_first/first_boot_manifest.rs",
            production_code(include_str!("../first_boot_manifest.rs")),
            1,
        ),
        (
            "identity_first/runtime/records.rs",
            production_code(include_str!("records.rs")),
            0,
        ),
        (
            "identity_first/runtime/build_preparation.rs",
            production_code(include_str!("build_preparation.rs")),
            0,
        ),
        (
            "identity_first/bridge.rs",
            production_code(include_str!("../bridge.rs")),
            0,
        ),
        (
            "identity_first/orchestrator.rs",
            production_code(include_str!("../orchestrator.rs")),
            0,
        ),
        (
            "identity_first/held_bootstrap.rs",
            production_code(include_str!("../held_bootstrap.rs")),
            0,
        ),
        (
            "identity_first/adapters.rs",
            production_code(include_str!("../adapters.rs")),
            0,
        ),
        (
            "unified_runtime/mod.rs",
            production_code(include_str!("../../unified_runtime/mod.rs")),
            0,
        ),
        (
            "unified_runtime/mob_entry.rs",
            production_code(include_str!("../../unified_runtime/mob_entry.rs")),
            0,
        ),
        (
            "rpc_gateway.rs",
            production_code(include_str!("../../rpc_gateway.rs")),
            0,
        ),
    ];
    for (file, production, allowed) in callers {
        let calls = production.matches("binding_spawned_for_identity(").count()
            - production
                .matches("fn binding_spawned_for_identity(")
                .count();
        assert_eq!(
            calls, allowed,
            "{file} reads an identity's membership from a binding's label or marker in {calls} \
             places; {allowed} are allowed until membership is read from Core's identity entry \
             fact"
        );
    }
}

/// Source guard: Meta's session bridge forwards every kind of fact
/// Core's member lifecycle journal holds. Its conversion of a journal record
/// (`member_lifecycle_fact`) names each of Core's six
/// `MemberLifecycleEvent` kinds, so none is dropped at the bridge: a legacy
/// member reset reaches the projection, whose classification owes nothing
/// for it.
#[test]
fn the_bridge_forwards_every_core_lifecycle_kind() {
    let bridge = production_code(include_str!("../bridge.rs"));
    let conversion = item_body(&bridge, "fn member_lifecycle_fact(");
    // Each kind with the fields of Core's that the conversion forwards: an
    // arm that leaves one to `..` drops it.
    for (kind, fields) in [
        (
            "Spawned",
            &[
                "agent_identity",
                "generation",
                "role",
                "identity_entry",
                "history_unavailable",
                "session_id",
                "rotation",
            ][..],
        ),
        (
            "Retired",
            &[
                "agent_identity",
                "generation",
                "role",
                "session_id",
                "identity_entry",
                "cause",
                "rotation",
            ][..],
        ),
        (
            "RetirementStarted",
            &["agent_identity", "generation", "rotation", "cause"][..],
        ),
        (
            "EntryAdopted",
            &["agent_identity", "generation", "origin"][..],
        ),
        (
            "Reset",
            &["agent_identity", "previous_generation", "new_generation"][..],
        ),
        ("MobReset", &[][..]),
    ] {
        let header = format!("MemberLifecycleEvent::{kind} {{");
        let Some(at) = conversion.find(&header) else {
            panic!("the bridge's conversion of Core's journal names no `{kind}`");
        };
        let pattern = &conversion[at..];
        let pattern = &pattern[..pattern.find('}').unwrap_or(pattern.len())];
        for field in fields {
            assert!(
                binds_field(pattern, field),
                "the bridge's conversion of `{kind}` drops its `{field}`"
            );
        }
    }
}

/// Whether the struct pattern `pattern` binds its field `field`, by that
/// exact name, to anything but `_`: `field` alone, or `field: binding`.
/// A longer name that holds `field` (`successor_role` for `role`) is not
/// that field.
fn binds_field(pattern: &str, field: &str) -> bool {
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let bytes = pattern.as_bytes();
    let mut from = 0;
    while let Some(at) = pattern[from..].find(field).map(|at| from + at) {
        let end = at + field.len();
        from = end;
        if (at > 0 && is_name(bytes[at - 1])) || bytes.get(end).copied().is_some_and(is_name) {
            continue;
        }
        let Some(binding) = pattern[end..].trim_start().strip_prefix(':') else {
            return true;
        };
        let binding = binding.trim_start();
        let name = &binding[..binding.bytes().take_while(|byte| is_name(*byte)).count()];
        if name != "_" {
            return true;
        }
    }
    false
}

/// The kind guard above reads a field by its exact name: a longer name that
/// holds it, or a binding to `_`, does not forward it.
#[test]
fn a_forwarded_field_is_bound_by_its_exact_name() {
    let pattern = "MemberLifecycleEvent::Retired {\n    agent_identity: member,\n    \
                   generation,\n    successor_role,\n    cause: _,\n    rotation,\n    ..";
    for field in ["agent_identity", "generation", "rotation"] {
        assert!(binds_field(pattern, field), "`{field}` is bound");
    }
    for field in ["role", "cause", "session_id"] {
        assert!(!binds_field(pattern, field), "`{field}` is not bound");
    }
}

/// The source guards above read what they should: the body of the item a
/// header opens, braces inside it included, and nothing past it.
#[test]
fn an_item_body_ends_where_its_braces_close() {
    let code = "fn other() { a(); }\nfn page_members(x: u8) -> u8 {\n    if x { b() } else { c() }\n}\nfn after() { d(); }\n";
    let body = item_body(code, "fn page_members(");
    assert!(body.starts_with('{') && body.ends_with('}'), "{body}");
    assert!(body.contains("b()") && body.contains("c()"), "{body}");
    assert!(!body.contains("d()") && !body.contains("a()"), "{body}");
    assert_eq!(item_body(code, "fn missing("), "");
}

/// The body of the first item `header` opens in `code` (code as
/// [`production_code`] answers it, so no literal or comment holds a brace):
/// from its first `{` to the brace that closes it. Empty when `code` holds
/// no such item.
fn item_body<'a>(code: &'a str, header: &str) -> &'a str {
    let Some(start) = code.find(header) else {
        return "";
    };
    let Some(open) = code[start..].find('{').map(|at| start + at) else {
        return "";
    };
    let mut depth = 0_usize;
    for (at, byte) in code.bytes().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &code[open..=at];
                }
            }
            _ => {}
        }
    }
    ""
}

/// A tool grant's seat of an identity Core holds a member of takes no Core
/// step: the grant proceeds on the member Core keeps, and nothing wakes.
#[tokio::test]
async fn a_grant_seat_of_an_identity_core_holds_takes_no_core_step() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let seated = identity("personal:seated");
    let outcomes = roster_pass(&runtime, &[spec(&seated)], None).await;
    assert!(pass_refusal(&outcomes[&seated]).is_none(), "{outcomes:?}");
    let applies = core.apply_calls.load(Ordering::SeqCst);

    runtime
        .seat_for_tool_grant(&seated)
        .await
        .expect("the grant proceeds on the member Core keeps");

    assert_eq!(
        core.apply_calls.load(Ordering::SeqCst),
        applies,
        "an identity Core holds takes no Core step"
    );
    assert_eq!(core.wakes.load(Ordering::SeqCst), 0, "nothing woke");
}

/// A grant never creates a member: an identity placed on a member host,
/// which Core holds no member of, is answered hosted on its first use by the
/// grant's one-identity declaration, and the grant's seat leaves it for that
/// first use. Nothing is created through the host and Core holds no member
/// of it, so the grant method then finds none (`subject_unknown`).
#[tokio::test]
async fn a_grant_seat_leaves_an_identity_hosted_on_its_first_use_for_it() {
    let core = Arc::new(SeatCore::default());
    let runtime = runtime_over(None, &core);
    let placed_identity = identity("personal:placed");
    let _ = roster_pass(&runtime, &[placed(&placed_identity)], None).await;

    runtime
        .seat_for_tool_grant(&placed_identity)
        .await
        .expect("the grant's seat answers");

    assert_eq!(
        core.creates.load(Ordering::SeqCst),
        0,
        "a grant creates no member through a host"
    );
    assert!(
        runtime
            .core_live_member(&placed_identity)
            .await
            .expect("Core's live member reads")
            .is_none(),
        "Core holds no member of the placed identity"
    );
}

/// A seat Core refuses (a lifecycle refusal of the door's declaration)
/// answers the door's typed refusal, the one a delivery to the identity
/// answers, and binds nothing: a grant refusal kind is for the request's own
/// faults, and this is the identity's lifecycle state with its own retry
/// rule.
#[tokio::test]
async fn a_grant_seat_core_refuses_answers_the_typed_refusal_a_delivery_answers() {
    let refused = identity("personal:refused");
    let core = Arc::new(SeatCore {
        refused: Some(refused.clone()),
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let _ = roster_pass(&runtime, &[spec(&refused)], None).await;

    let grant_seat = runtime
        .seat_for_tool_grant(&refused)
        .await
        .expect_err("Core refuses the grant's seat");
    let delivery = runtime
        .materialize(&refused)
        .await
        .expect_err("Core refuses the delivery's seat");

    assert_eq!(
        (
            crate::rpc::identity_error_code(&grant_seat),
            grant_seat.structured_data()
        ),
        (
            crate::rpc::identity_error_code(&delivery),
            delivery.structured_data()
        ),
        "the grant answers the delivery's typed refusal: {grant_seat} / {delivery}"
    );
    assert_eq!(core.session_of(&refused), None, "nothing is bound");
}

/// Which record holds an identity's spec, for each identity management Core
/// answers: the host's roster for a command-driven identity, its row for one
/// whose record is its row in the mob's identity store, and the typed
/// refusal for an identity a host adopted through an identity intent row
/// (`IdentityHostAdopted`) or whose row does not read (history unavailable).
/// Every lifecycle verb asks this first, so the first two are served and the
/// last two are refused, as they always were.
#[test]
fn the_record_that_holds_an_identitys_spec_is_read_from_cores_management() {
    use meerkat_mob::MemberIdentityManagement as Management;
    let alice = identity("personal:alice");
    assert_eq!(
        IdentityRuntime::spec_record_of(Management::CommandDriven, &alice).ok(),
        Some(created::SpecRecord::Roster)
    );
    assert_eq!(
        IdentityRuntime::spec_record_of(Management::CreatedEntry, &alice).ok(),
        Some(created::SpecRecord::Store)
    );
    assert!(matches!(
        IdentityRuntime::spec_record_of(Management::IntentManaged, &alice),
        Err(IdentityRuntimeError::IdentityHostAdopted { identity }) if identity == alice
    ));
    assert!(matches!(
        IdentityRuntime::spec_record_of(Management::IntentUnreadable, &alice),
        Err(IdentityRuntimeError::IdentityHistoryUnavailable { .. })
    ));
}

/// Source guard: where an identity's record lives is asked in one module,
/// `runtime/created.rs` (through the session bridge's reads of Core). No
/// other production code of the identity runtime, its topology, its grants,
/// its build wiring or its surfaces reads an entry's origin, the management
/// kind of an identity whose record is its row, or the registration's own
/// note of the record it was read from: every verb, read, grant, wake and
/// delivery has one path for every identity. The offline identity reset
/// keeps its typed refusal and is not listed.
#[test]
fn where_an_identitys_record_lives_is_asked_in_one_module() {
    let files = [
        ("identity_first/runtime.rs", include_str!("../runtime.rs")),
        (
            "identity_first/runtime/declare.rs",
            include_str!("declare.rs"),
        ),
        (
            "identity_first/runtime/lifecycle_projection.rs",
            include_str!("lifecycle_projection.rs"),
        ),
        (
            "identity_first/runtime/records.rs",
            include_str!("records.rs"),
        ),
        (
            "identity_first/runtime/build_preparation.rs",
            include_str!("build_preparation.rs"),
        ),
        (
            "identity_first/runtime/tool_grant_seat.rs",
            include_str!("tool_grant_seat.rs"),
        ),
        (
            "identity_first/orchestrator.rs",
            include_str!("../orchestrator.rs"),
        ),
        (
            "identity_first/build_preparer.rs",
            include_str!("../build_preparer.rs"),
        ),
        (
            "identity_first/customizer_tools.rs",
            include_str!("../customizer_tools.rs"),
        ),
        (
            "identity_first/held_bootstrap.rs",
            include_str!("../held_bootstrap.rs"),
        ),
        (
            "topology_control.rs",
            include_str!("../../topology_control.rs"),
        ),
        (
            "rpc/tool_grant_methods.rs",
            include_str!("../../rpc/tool_grant_methods.rs"),
        ),
        ("gateway_wiring.rs", include_str!("../../gateway_wiring.rs")),
        ("http_console.rs", include_str!("../../http_console.rs")),
        ("rpc.rs", include_str!("../../rpc.rs")),
        (
            "rpc/operator_methods.rs",
            include_str!("../../rpc/operator_methods.rs"),
        ),
        (
            "rpc/mob_methods.rs",
            include_str!("../../rpc/mob_methods.rs"),
        ),
        (
            "schedule_wiring.rs",
            include_str!("../../schedule_wiring.rs"),
        ),
    ];
    for (file, source) in files {
        let production = production_code(source);
        for read in [
            "is_created_entry(",
            "is_declared_entry(",
            "IdentityEntryOrigin::",
            "MemberIdentityManagement::CreatedEntry",
            ".created_identities()",
            ".created_identity(",
            ".created_identities_of(",
            ".created_identity_names()",
        ] {
            assert!(
                !production.contains(read),
                "{file} asks where an identity's record lives (`{read}`): only \
                 runtime/created.rs does"
            );
        }
        // The registration's own note of the record it was read from: a
        // field read `.created`, never a name that merely starts with it.
        let noted = production
            .match_indices(".created")
            .filter(|(at, read)| {
                !production[at + read.len()..]
                    .starts_with(|next: char| next.is_alphanumeric() || next == '_')
            })
            .count();
        assert_eq!(
            noted, 0,
            "{file} reads the registration's note of where its record lives in {noted} places: \
             only runtime/created.rs does"
        );
    }
    // The session bridge is the one other place: it answers the seam's reads
    // of Core, and it requests a seat as Core seats the identity. Its one
    // read of an entry's custody (`entry_custody_of`) is asked where a seat
    // is requested (the fresh life's rotation) and where a wake reads the
    // identity's intent, and nowhere else: a third caller is a third place
    // that keys on where the record lives.
    let bridge = production_code(include_str!("../bridge.rs"));
    let custody_reads = bridge.matches("entry_custody_of(").count()
        - bridge.matches("fn entry_custody_of(").count();
    assert_eq!(
        custody_reads, 3,
        "identity_first/bridge.rs reads an entry's custody in {custody_reads} places; 3 are \
         its own (the entry-custody answer, the rotation's seat request and the wake's intent \
         read)"
    );
    assert_eq!(
        bridge.matches("store_owned_seat_spec(").count()
            - bridge.matches("fn store_owned_seat_spec(").count(),
        1,
        "identity_first/bridge.rs requests the seat of an identity whose record is its row in \
         one place, the rotation"
    );
}

/// A warm's wait for a member's session ends with the session's answer, at
/// its bound when the session does not answer, and at once when the
/// runtime's foreground operations close first.
#[tokio::test(start_paused = true)]
async fn a_wait_for_a_members_session_ends_at_its_answer_its_bound_or_the_close() {
    use super::records::{SessionAnswer, answer_within};

    let bound = Duration::from_secs(10);
    let (close, mut closed) = tokio::sync::watch::channel(false);

    // The session answers: the answer is taken.
    assert_eq!(
        answer_within(async { 7_u8 }, &mut closed, bound).await,
        SessionAnswer::Answered(7)
    );

    // The session never answers: the wait ends at the bound, not before.
    let started = tokio::time::Instant::now();
    assert_eq!(
        answer_within(std::future::pending::<u8>(), &mut closed, bound).await,
        SessionAnswer::Missed
    );
    let waited = started.elapsed();
    assert!(
        (bound..bound + Duration::from_secs(1)).contains(&waited),
        "the wait lasted its bound: {waited:?}"
    );

    // The foreground operations close while the session is silent: the wait
    // ends there, long before the bound.
    let started = tokio::time::Instant::now();
    let closing = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        close.send_replace(true);
        close
    });
    assert_eq!(
        answer_within(std::future::pending::<u8>(), &mut closed, bound).await,
        SessionAnswer::Closing
    );
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(1)..Duration::from_secs(2)).contains(&waited),
        "the wait ended at the close: {waited:?}"
    );
    let _close = closing.await.expect("the close ran");

    // Closed already: a silent session is not waited for at all, and an
    // answer that is ready is still taken first.
    assert_eq!(
        answer_within(std::future::pending::<u8>(), &mut closed, bound).await,
        SessionAnswer::Closing
    );
    assert_eq!(
        answer_within(async { 9_u8 }, &mut closed, bound).await,
        SessionAnswer::Answered(9)
    );
}

/// A host customizer that counts the builds it is asked for and refuses
/// each one from a count on.
struct ComposesUpTo {
    asked: AtomicUsize,
    refuses_from: AtomicUsize,
}

#[async_trait::async_trait]
impl AgentCustomizer for ComposesUpTo {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), crate::identity_first::CustomizerError> {
        if self.asked.fetch_add(1, Ordering::SeqCst) >= self.refuses_from.load(Ordering::SeqCst) {
            return Err(crate::identity_first::CustomizerError::BuildFailed(
                "the host refuses the build".to_string(),
            ));
        }
        Ok(())
    }
}

/// The compaction floor the maintenance rebuilds of these rows name.
fn rebuild_floor() -> std::num::NonZeroU64 {
    std::num::NonZeroU64::new(4096).expect("a non-zero floor")
}

/// A maintenance rebuild of `identity`'s member as it stands, naming
/// [`rebuild_floor`] over `registry`: the first rebuild of a
/// `meta/compact_member` call.
async fn rebuild_with_a_floor(
    runtime: &IdentityRuntime,
    identity: &AgentIdentity,
    registry: &crate::identity_first::CompactionFloorRegistry,
) -> Result<(SessionId, CapturedIncarnation), CompactionRebuildError> {
    let expected = runtime
        .capture_incarnation(identity)
        .await
        .expect("the member's incarnation reads");
    runtime
        .rebuild_compaction_owner(
            identity,
            &expected,
            None,
            crate::identity_first::bridge::CompactionFloorChange {
                registry,
                operation_id: "row",
                floor: Some(rebuild_floor()),
            },
        )
        .await
}

/// Core's member for `identity` after a row's rebuild: whether Core holds
/// one, and whether it holds it on `session`.
fn held_on(core: &SeatCore, identity: &AgentIdentity, session: &SessionId) -> (bool, bool) {
    let live = core
        .core
        .live_member(identity)
        .expect("Core's live member reads");
    (
        live.is_some(),
        live.is_some_and(|member| member.session_id.as_ref() == Some(session)),
    )
}

/// A Core whose one-step successor does not serve the member (it answers
/// that the member is fork-derived), and which keeps `session` in its store
/// beyond the member: with no member on it, the session reads archived. It
/// admits a delivery to a member it holds.
fn core_that_does_not_serve_the_member(session: &SessionId) -> Arc<SeatCore> {
    Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        admits_deliveries: true,
        sessions_outlive_members: true,
        successor_unsupported_for_mode: Some("the member is fork-derived".to_string()),
        ..SeatCore::default()
    })
}

/// A maintenance rebuild that names a compaction floor, for a roster
/// identity's member Core's one-step successor does not serve: the step
/// composes the seat's build, Core refuses the step, and the member is
/// retired; the wake's declaration seats the identity again, and the
/// production bridge lowers the call's floor into that seat while the
/// call's registry entry is armed; Core then refuses the wake. The floor
/// would stay on the seat the declaration made.
///
/// The rebuild asks for the seat without the floor as every other seat is
/// asked for: the host composes its build first, Core answers again that no
/// one-step successor serves the member, and the member is retired, so that
/// no seat carries the floor. A retired member holds no seat, and its
/// session, which Core keeps in its store, reads archived while no member
/// is on it: a restart then ends the mobs the session owns. So the rebuild
/// seats the identity again at once, through the wake's own door, with the
/// build the host composed for the step and nothing lent by the registry:
/// Core seats the member on its session, and the wake, refused again,
/// leaves it seated.
///
/// RED when the failed rebuild retires the member and stops there: Core
/// holds no member, its session is left archived in the store, and the
/// host was asked for the step's build only. The record the first step
/// wrote goes with the floor, so the identity records' store lists none:
/// RED too when a rebuild that took its floor off again leaves the record.
#[tokio::test]
async fn a_floor_rebuild_whose_wake_fails_after_its_declaration_seated_the_member_seats_it_again() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = core_that_does_not_serve_the_member(&session);
    let runtime = runtime_over(None, &core);
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    runtime.set_identity_records(Arc::clone(&records), FLOOR_RECORDS_MOB.to_string());
    let customizer = Arc::new(ComposesUpTo {
        asked: AtomicUsize::new(0),
        refuses_from: AtomicUsize::new(usize::MAX),
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    let asked_before = customizer.asked.load(Ordering::SeqCst);
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::MobNotRunning);
    let registry = crate::identity_first::CompactionFloorRegistry::default();

    let failure = rebuild_with_a_floor(&runtime, &alice, &registry)
        .await
        .expect_err("Core refuses the rebuild's wake");

    let recorded = listed_floor_records(&records).await.len();
    assert_eq!(
        (
            held_on(&core, &alice, &session),
            registry.get(&alice),
            failure.floor_left_on_seat.is_some(),
            customizer.asked.load(Ordering::SeqCst) - asked_before,
            recorded,
        ),
        ((true, true), None, false, 2, 0),
        "((whether Core holds a member, whether it holds it on the session it keeps in its \
         store), the registry's floor, whether the answer says the floor was left, the builds \
         the host was asked for: the first step's and the removal's, which seats the member \
         after the retire, how many records of the floor the store lists): {failure:?}"
    );
}

/// The same rebuild when the host composes the first step's build and
/// refuses every build after it. The removal is asked for as every seat is:
/// the host composes its build first, and a build it refuses refuses the
/// step before anything is retired. The member the declaration seated keeps
/// its seat, with the floor on it; the answer says that the floor may still
/// be on the seat, and the registry entry is kept with the removal owed.
/// The member answers its next delivery.
///
/// RED when the rebuild retires the member before its seat's build is known
/// to compose: Core holds no member, the registry entry is gone, the answer
/// names no floor, and the delivery finds no seat the host will build.
#[tokio::test]
async fn a_floor_rebuild_whose_host_refuses_the_removal_keeps_the_member_seated() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = core_that_does_not_serve_the_member(&session);
    let runtime = runtime_over(None, &core);
    let customizer = Arc::new(ComposesUpTo {
        asked: AtomicUsize::new(0),
        refuses_from: AtomicUsize::new(usize::MAX),
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    // The host composes the first step's build and refuses every build
    // after it.
    let asked_before = customizer.asked.load(Ordering::SeqCst);
    customizer
        .refuses_from
        .store(asked_before + 1, Ordering::SeqCst);
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::MobNotRunning);
    let registry = crate::identity_first::CompactionFloorRegistry::default();

    let failure = rebuild_with_a_floor(&runtime, &alice, &registry)
        .await
        .expect_err("Core refuses the rebuild's wake");

    assert_eq!(
        (
            held_on(&core, &alice, &session),
            registry.owed_removal(&alice),
            failure.floor_left_on_seat.is_some(),
            customizer.asked.load(Ordering::SeqCst) - asked_before,
        ),
        ((true, true), Some(rebuild_floor()), true, 2),
        "((whether Core holds a member, whether it holds it on the session it keeps in its \
         store), the floor whose removal the registry owes, whether the answer says the floor \
         was left, the builds the host was asked for: the first step's, and the removal's it \
         refused): {failure:?}"
    );

    // The member kept its seat: its next delivery is admitted.
    *lock(&core.wake_refusal) = None;
    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the member that kept its seat answers a delivery");
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
}

/// The same failure for a member that is retired without a build on every
/// path (here: its session bridge does not say whether the session outlives
/// its member, so no one-step successor is asked for and no build is
/// composed for one; a member placed on another host, one that holds no
/// session and one whose session is kept in memory only are retired the
/// same way). The first step retires it, the wake's declaration composes
/// the seat's build and seats it with the floor, and Core refuses the wake.
/// The removal retires it again, so that no seat carries the floor, and
/// seats the identity again through the wake's own door, which composes
/// that seat's build: a host that refuses it leaves the identity without a
/// member until its next delivery. The floor is off all the same: the
/// registry entry is gone and the answer names no floor.
///
/// Not red before this change: it pins what stays for these members.
#[tokio::test]
async fn a_floor_rebuild_of_a_member_retired_without_a_build_can_leave_no_member() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        archived: vec![session.clone()],
        resumes_onto_session: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    let customizer = Arc::new(ComposesUpTo {
        asked: AtomicUsize::new(0),
        refuses_from: AtomicUsize::new(usize::MAX),
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    // The host composes the build of the seat the wake's declaration makes
    // and refuses every build after it.
    let asked_before = customizer.asked.load(Ordering::SeqCst);
    customizer
        .refuses_from
        .store(asked_before + 1, Ordering::SeqCst);
    *lock(&core.wake_refusal) = Some(meerkat_mob::MemberWakeRefusal::MobNotRunning);
    let registry = crate::identity_first::CompactionFloorRegistry::default();

    let failure = rebuild_with_a_floor(&runtime, &alice, &registry)
        .await
        .expect_err("Core refuses the rebuild's wake");

    assert_eq!(
        (
            held_on(&core, &alice, &session),
            registry.get(&alice),
            failure.floor_left_on_seat.is_some(),
            customizer.asked.load(Ordering::SeqCst) - asked_before,
        ),
        ((false, false), None, false, 2),
        "((whether Core holds a member, whether it holds it on the session it keeps in its \
         store), the registry's floor, whether the answer says the floor was left, the builds \
         the host was asked for: the declaration's seat, and the seat after the retire it \
         refused): {failure:?}"
    );
}

/// The removal a later call finishes
/// ([`IdentityRuntime::take_off_owed_compaction_floor`]) for a member
/// Core's one-step successor does not serve: the step composes the seat's
/// build, Core refuses the step, and the member is retired. It is seated
/// again at once with the build composed for the step, so the host is
/// asked for one build and that build seats the member, on the session
/// Core keeps in its store.
///
/// RED when the removal retires the member and forgets the build: Core
/// holds no member, and its session is left archived in the store.
#[tokio::test]
async fn an_owed_floor_removal_seats_a_member_no_successor_serves_again() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = core_that_does_not_serve_the_member(&session);
    let runtime = runtime_over(None, &core);
    let customizer = Arc::new(ComposesUpTo {
        asked: AtomicUsize::new(0),
        refuses_from: AtomicUsize::new(usize::MAX),
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    let asked_before = customizer.asked.load(Ordering::SeqCst);

    runtime
        .take_off_owed_compaction_floor(&alice)
        .await
        .expect("the owed removal is carried out");

    assert_eq!(
        (
            held_on(&core, &alice, &session),
            customizer.asked.load(Ordering::SeqCst) - asked_before,
        ),
        ((true, true), 1),
        "((whether Core holds a member, whether it holds it on the session it keeps in its \
         store), the builds the host was asked for)"
    );
}

/// The same removal when the host refuses the build of the seat it asks
/// for: the step composes first, so the refusal comes before Core is asked
/// and nothing is retired. The removal answers the refusal, the member
/// keeps its seat on the session Core keeps in its store, and it answers
/// its next delivery.
///
/// Not red before this change: the later call's removal composed first
/// already. It pins that a refusing host costs that member no seat.
#[tokio::test]
async fn an_owed_floor_removal_whose_host_refuses_keeps_the_member_seated() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = core_that_does_not_serve_the_member(&session);
    let runtime = runtime_over(None, &core);
    let customizer = Arc::new(ComposesUpTo {
        asked: AtomicUsize::new(0),
        refuses_from: AtomicUsize::new(usize::MAX),
    });
    runtime
        .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
        .await;
    register_live(&runtime, &core.core, spec(&alice), 0, session.clone())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    // The host refuses every build from here on.
    let asked_before = customizer.asked.load(Ordering::SeqCst);
    customizer
        .refuses_from
        .store(asked_before, Ordering::SeqCst);

    let refused = runtime.take_off_owed_compaction_floor(&alice).await;

    assert_eq!(
        (
            refused.is_err(),
            held_on(&core, &alice, &session),
            customizer.asked.load(Ordering::SeqCst) - asked_before,
        ),
        (true, (true, true), 1),
        "(whether the removal answers a refusal, (whether Core holds a member, whether it \
         holds it on the session it keeps in its store), the builds the host was asked for): \
         {refused:?}"
    );

    // The member kept its seat: its next delivery is admitted.
    runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the member that kept its seat answers a delivery");
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
}

/// A runtime whose Core is `core` and which holds `registry`, the floor
/// registry of the compaction verb, as a gateway's composition hands it.
fn runtime_with_floors(
    core: &Arc<SeatCore>,
    registry: &Arc<crate::identity_first::CompactionFloorRegistry>,
) -> Arc<IdentityRuntime> {
    Arc::new(
        IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: Arc::new(LocalContinuityStore::in_memory().expect("store")),
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: "seat-rows".to_string(),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(core.clone()),
            default_timeout: None,
        })
        .with_compaction_floors(Arc::clone(registry)),
    )
}

/// A member whose floor removal is owed, for the rows about the delivery
/// door: the runtime that holds the verb's registry, the registry, the
/// host's customizer, and what was counted before the row's deliveries.
struct OwedFloorRemoval {
    runtime: Arc<IdentityRuntime>,
    registry: Arc<crate::identity_first::CompactionFloorRegistry>,
    customizer: Arc<ComposesUpTo>,
    /// The builds the host was asked for before the row's deliveries.
    asked_before: usize,
    /// The seats Core was asked for before the row's deliveries.
    seats_before: usize,
}

impl OwedFloorRemoval {
    /// `identity`'s member, built on `session` over `core`, with the
    /// removal of [`rebuild_floor`] owed in the registry, as a maintenance
    /// call leaves it that could not take its floor off, and a host that
    /// composes every build it is asked for.
    async fn of(core: &Arc<SeatCore>, identity: &AgentIdentity, session: &SessionId) -> Self {
        let registry = Arc::new(crate::identity_first::CompactionFloorRegistry::default());
        let runtime = runtime_with_floors(core, &registry);
        let customizer = Arc::new(ComposesUpTo {
            asked: AtomicUsize::new(0),
            refuses_from: AtomicUsize::new(usize::MAX),
        });
        runtime
            .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
            .await;
        register_live(&runtime, &core.core, spec(identity), 0, session.clone())
            .await
            .expect("registered live");
        runtime
            .materialize(identity)
            .await
            .expect("the member is built");
        registry.owe_removal(identity, "an earlier call", rebuild_floor());
        Self {
            asked_before: customizer.asked.load(Ordering::SeqCst),
            seats_before: lock(&core.seat_calls).len(),
            runtime,
            registry,
            customizer,
        }
    }

    /// What a row reads after its deliveries: the removals Core was asked
    /// for (a same-session successor with no floor), the removal the
    /// registry still owes, the builds the host was asked for, the seats
    /// Core was asked for, and the deliveries Core admitted.
    fn facts(
        &self,
        core: &SeatCore,
        identity: &AgentIdentity,
    ) -> (usize, Option<std::num::NonZeroU64>, usize, usize, usize) {
        (
            lock(&core.successors)
                .iter()
                .filter(|(_, _, floor)| *floor == Some(None))
                .count(),
            self.registry.owed_removal(identity),
            self.customizer.asked.load(Ordering::SeqCst) - self.asked_before,
            lock(&core.seat_calls).len() - self.seats_before,
            lock(&core.delivered).len(),
        )
    }
}

/// The removal a maintenance call left owed, at the member's deliveries
/// (the delivery door, `IdentityRuntime::seat_for_admission`). While the
/// runtime that hosts the member's session holds work for it, a delivery
/// asks for nothing, the host is not asked for a build, and the removal
/// stays owed. The first delivery that finds no work asks the step every
/// seat is asked through with no floor, and the registry entry goes. Both
/// deliveries are admitted.
///
/// RED before the delivery door tried the removal: the delivery after the
/// work asked Core for no successor, and the removal stayed owed.
#[tokio::test]
async fn an_owed_floor_removal_waits_for_a_delivery_that_finds_the_member_without_work() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(true)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;

    owed.runtime
        .send(&alice, &text("while the member is in a run"))
        .await
        .expect("a delivery to a member in a run is admitted");
    let in_a_run = owed.facts(&core, &alice);

    *lock(&core.holds_work) = Some(false);
    owed.runtime
        .send(&alice, &text("after the run"))
        .await
        .expect("the delivery after the run is admitted");
    let after_the_run = owed.facts(&core, &alice);

    assert_eq!(
        (in_a_run, after_the_run),
        ((0, Some(rebuild_floor()), 0, 0, 1), (1, None, 1, 0, 2)),
        "(the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), after a delivery \
         to a member in a run and after the first delivery that finds it without work"
    );
}

/// The same door when the host refuses the build of the seat without the
/// floor: the try is refused before Core is asked, the member keeps its
/// seat with the floor, the delivery is admitted and the removal stays
/// owed. The next delivery tries again.
///
/// RED before the delivery door tried the removal: the host was asked for
/// no build.
#[tokio::test]
async fn an_owed_floor_removal_a_host_refuses_at_a_delivery_is_tried_again_at_the_next() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;
    // The host refuses every build from here on.
    owed.customizer
        .refuses_from
        .store(owed.asked_before, Ordering::SeqCst);

    for delivery in ["first", "second"] {
        owed.runtime
            .send(&alice, &text(delivery))
            .await
            .expect("the member that kept its seat answers a delivery");
    }

    assert_eq!(
        (owed.facts(&core, &alice), held_on(&core, &alice, &session)),
        ((0, Some(rebuild_floor()), 2, 0, 2), (true, true)),
        "((the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), (whether Core \
         holds a member, whether it holds it on its session)) after two deliveries"
    );
}

/// A bridge that cannot say whether the member's session holds work (the
/// default of [`SessionBridge::member_session_holds_work`]): no delivery
/// tries the removal. Nothing is asked of the host or of Core, and the
/// removal stays owed for the verb's next call. The first delivery asks the
/// bridge once and leaves the removal to the verb; the second asks nothing.
///
/// Not red before this change, which adds the door: it pins that a
/// missing read is not taken for "no work", and that the member is left to
/// the verb once, not at every delivery.
#[tokio::test]
async fn an_owed_floor_removal_is_left_to_the_verb_when_the_members_work_cannot_be_read() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;

    for delivery in ["first", "second"] {
        owed.runtime
            .send(&alice, &text(delivery))
            .await
            .expect("the delivery is admitted");
    }

    assert_eq!(
        (
            owed.facts(&core, &alice),
            core.holds_work_asked.load(Ordering::SeqCst)
        ),
        ((0, Some(rebuild_floor()), 0, 0, 2), 1),
        "((the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), how often the \
         bridge was asked whether the member holds work) after two deliveries"
    );
}

/// A member Core's one-step successor does not serve: taking its floor off
/// retires it before its next seat is made, and a seat that is then
/// refused leaves the identity without a member. A delivery does not start
/// that. The host composes the seat's build, Core answers that its step
/// does not serve the member, and the member is left on its seat with the
/// floor: nothing is retired and no seat is asked for. The delivery is
/// admitted, the removal stays owed for the verb's next call, and the next
/// delivery asks the host for nothing.
///
/// RED before the delivery door tried the removal: the host was asked for
/// no build. It pins that the door never retires a member.
#[tokio::test]
async fn an_owed_floor_removal_that_would_retire_the_member_is_not_made_at_a_delivery() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = core_that_does_not_serve_the_member(&session);
    *lock(&core.holds_work) = Some(false);
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;

    owed.runtime
        .send(&alice, &text("first"))
        .await
        .expect("the member that kept its seat answers a delivery");
    let first = (owed.facts(&core, &alice), held_on(&core, &alice, &session));
    owed.runtime
        .send(&alice, &text("second"))
        .await
        .expect("the member that kept its seat answers a delivery");
    let second = (owed.facts(&core, &alice), held_on(&core, &alice, &session));

    assert_eq!(
        (first, second),
        (
            ((0, Some(rebuild_floor()), 1, 0, 1), (true, true)),
            ((0, Some(rebuild_floor()), 1, 0, 2), (true, true)),
        ),
        "((the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), (whether Core \
         holds a member, whether it holds it on its session)) after the first delivery and \
         after the second"
    );
}

/// One of the four kinds of member that are retired with no build composed
/// for a successor (here a session kept in memory only): a delivery leaves
/// such a member on its seat with the floor. Nothing is asked of the host
/// or of Core, and the removal stays owed for the verb's next call.
///
/// Not red before this change, which adds the door: it pins that the door
/// never retires a member.
#[tokio::test]
async fn an_owed_floor_removal_of_a_member_retired_without_a_build_is_not_made_at_a_delivery() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        sessions_in_memory: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;

    for delivery in ["first", "second"] {
        owed.runtime
            .send(&alice, &text(delivery))
            .await
            .expect("the member that kept its seat answers a delivery");
    }

    assert_eq!(
        (
            owed.facts(&core, &alice),
            held_on(&core, &alice, &session),
            core.holds_work_asked.load(Ordering::SeqCst)
        ),
        ((0, Some(rebuild_floor()), 0, 0, 2), (true, true), 1),
        "((the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), (whether Core \
         holds a member, whether it holds it on its session), how often the bridge was asked \
         whether the member holds work: the first delivery left the member to the verb) after \
         two deliveries"
    );
}

/// A member that takes up work while the host composes the build of its
/// seat without the floor: the door asks whether the member holds work once
/// more, after the compose and right before Core is asked, and leaves the
/// member as it is. Core is asked for nothing, the delivery is admitted and
/// the removal stays owed. The next delivery, which finds no work at either
/// ask, takes the floor off.
///
/// Not red before this change, which adds the door. It is red when the ask
/// after the compose is taken out: the first delivery then asks Core for
/// the successor of a member that holds work.
#[tokio::test]
async fn an_owed_floor_removal_is_not_made_for_a_member_that_takes_up_work_during_the_compose() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;
    // No work before the host is asked for the build, work after it.
    lock(&core.holds_work_next).extend([Some(false), Some(true)]);

    owed.runtime
        .send(&alice, &text("while the member takes up work"))
        .await
        .expect("the member that kept its seat answers a delivery");
    let took_up_work = (owed.facts(&core, &alice), held_on(&core, &alice, &session));

    owed.runtime
        .send(&alice, &text("after the work"))
        .await
        .expect("the delivery after the work is admitted");
    let after_the_work = owed.facts(&core, &alice);

    assert_eq!(
        (took_up_work, after_the_work),
        (
            ((0, Some(rebuild_floor()), 1, 0, 1), (true, true)),
            (1, None, 2, 0, 2)
        ),
        "(((the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted), (whether Core \
         holds a member, whether it holds it on its session)) after a delivery during whose \
         compose the member took up work, and the first five after the next delivery)"
    );
}

/// One delivery that asks the door for the member's seat more than once
/// (the governed door asks again at every bind, after its binder answered
/// "not now") tries an owed removal at its first bind alone: a later bind
/// asks the host for no build and warns of nothing.
///
/// RED before the door told a delivery's first bind from a later one: the
/// later bind asked the host for a second build. The row asks the door
/// itself; that the governed door names its later binds as such is read in
/// its loop, since this fixture has no controller for a governed bind.
#[tokio::test]
async fn an_owed_floor_removal_is_tried_at_the_first_bind_of_a_delivery_alone() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;
    // The host refuses every build from here on, so the removal stays owed
    // and a second try would ask it again.
    owed.customizer
        .refuses_from
        .store(owed.asked_before, Ordering::SeqCst);

    owed.runtime
        .seat_for_admission(&alice, None, None, super::DeliveryBind::First)
        .await
        .expect("the door seats nothing and answers the delivery's first bind");
    let first_bind = owed.facts(&core, &alice);
    owed.runtime
        .seat_for_admission(&alice, None, None, super::DeliveryBind::Again)
        .await
        .expect("the door seats nothing and answers the delivery's later bind");
    let later_bind = owed.facts(&core, &alice);

    assert_eq!(
        (first_bind, later_bind),
        (
            (0, Some(rebuild_floor()), 1, 0, 0),
            (0, Some(rebuild_floor()), 1, 0, 0)
        ),
        "(the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted) after the first \
         bind of one delivery and after a later bind of it"
    );
}

/// A delivery that its door refuses makes no removal. The try first makes
/// the two checks every door makes of a delivery: the alias the delivery
/// expects is the member's current one, and the registered row carries the
/// spec digest the delivery expects. For a delivery either refuses it tries
/// nothing: the host is asked for no build and the removal stays owed. The
/// door's caller makes the same checks for the delivery and answers the
/// refusal.
///
/// RED before the try made those checks first: each such delivery asked
/// the host for a build.
#[tokio::test]
async fn an_owed_floor_removal_is_not_tried_for_a_delivery_its_door_refuses() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    let owed = OwedFloorRemoval::of(&core, &alice, &session).await;
    // The host refuses every build from here on, so a try shows as a build
    // asked for and the removal stays owed either way.
    owed.customizer
        .refuses_from
        .store(owed.asked_before, Ordering::SeqCst);

    // A delivery that expects another identity's alias.
    owed.runtime
        .seat_for_admission(
            &alice,
            Some("personal:bob"),
            None,
            super::DeliveryBind::First,
        )
        .await
        .expect("the door seats nothing; its caller refuses the alias");
    let another_alias = owed.facts(&core, &alice);
    // A delivery that expects a spec digest the registered row does not
    // carry.
    owed.runtime
        .seat_for_admission(
            &alice,
            None,
            Some("not-the-registered-digest"),
            super::DeliveryBind::First,
        )
        .await
        .expect("the door seats nothing; its caller refuses the digest");
    let another_digest = owed.facts(&core, &alice);

    assert_eq!(
        (another_alias, another_digest),
        (
            (0, Some(rebuild_floor()), 0, 0, 0),
            (0, Some(rebuild_floor()), 0, 0, 0)
        ),
        "(the removals Core was asked for, the removal still owed, the builds the host was \
         asked for, the seats Core was asked for, the deliveries admitted) after a delivery \
         that expects another alias and after one that expects another spec digest"
    );
}

/// The mob the rows below keep their compaction floor records under.
const FLOOR_RECORDS_MOB: &str = "floor-records";

/// What a row below reads of a process once it has delivered: the
/// compaction floor change of each same-session successor Core was asked
/// for, in order and whichever process asked for it; the removal the
/// process's registry owes; the builds the process's host was asked for
/// since the process started; how many records the store lists; and the
/// deliveries Core admitted.
type FloorFacts = (
    Vec<FloorChange>,
    Option<std::num::NonZeroU64>,
    usize,
    usize,
    usize,
);

/// The Core of the rows below: it has the one-step same-session successor,
/// admits deliveries, answers that a member's session holds no work, and
/// keeps its member lifecycle journal.
fn floor_record_core() -> Arc<SeatCore> {
    let core = Arc::new(SeatCore {
        one_step_successor: true,
        admits_deliveries: true,
        holds_work: StdMutex::new(Some(false)),
        ..SeatCore::default()
    });
    core.core.keep_journal();
    core
}

/// The compaction floor records `records` lists for [`FLOOR_RECORDS_MOB`].
async fn listed_floor_records(
    records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
) -> Vec<crate::runtime::CompactionFloorRecord> {
    records
        .compaction_floor_records(FLOOR_RECORDS_MOB)
        .await
        .expect("the compaction floor records list")
}

/// Write the record a stopped process left for `identity` into `records`:
/// the floor [`rebuild_floor`] that the call `operation-1` was about to put
/// on the seat of the identity's incarnation `generation`, with
/// `asked_after`, the head of Core's journal that process read before its
/// step (`None` when it read none). The store keeps the record.
async fn seed_floor_record(
    records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    identity: &AgentIdentity,
    generation: u64,
    asked_after: Option<u64>,
) {
    seed_floor_record_of(records, identity, generation, asked_after, None).await;
}

/// [`seed_floor_record`], for a record that names `incarnation` of the mob
/// (`None`: the record names none).
async fn seed_floor_record_of(
    records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    identity: &AgentIdentity,
    generation: u64,
    asked_after: Option<u64>,
    incarnation: Option<String>,
) {
    let record = crate::runtime::CompactionFloorRecord::new(
        FLOOR_RECORDS_MOB,
        identity.as_str(),
        rebuild_floor(),
        "operation-1",
        1_700_000_000_000,
    )
    .with_incarnation(incarnation)
    .with_seat(Some(generation), None)
    .with_asked_after(asked_after);
    records
        .set_compaction_floor_record(&record)
        .await
        .expect("the record is written");
    assert_eq!(
        listed_floor_records(records).await,
        vec![record],
        "the store keeps the record a stopped process left"
    );
}

/// One process over a Core and a record store that outlive it, for the rows
/// about the compaction floor a stopped process left on a seat: the runtime,
/// which holds a floor registry of its own as a gateway's composition hands
/// it, that registry, the host's customizer, and what was counted when the
/// process had started.
struct FloorProcess {
    runtime: Arc<IdentityRuntime>,
    registry: Arc<crate::identity_first::CompactionFloorRegistry>,
    customizer: Arc<ComposesUpTo>,
    /// The builds the host was asked for while the process started.
    asked_before: usize,
}

impl FloorProcess {
    /// A process over `core` that keeps its identity records in `records`
    /// under [`FLOOR_RECORDS_MOB`], with a floor registry that holds nothing
    /// and a host that composes every build it is asked for. The process
    /// that starts `identity` names the session Core seats its member on
    /// (`seat`), and builds the member. A process that follows a stopped one
    /// names none: it registers the identity, whose member Core already
    /// holds, as a restart registers it, and builds nothing.
    async fn start(
        core: &Arc<SeatCore>,
        records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
        identity: &AgentIdentity,
        seat: Option<&SessionId>,
    ) -> Self {
        let registry = Arc::new(crate::identity_first::CompactionFloorRegistry::default());
        let runtime = runtime_with_floors(core, &registry);
        runtime.set_identity_records(Arc::clone(records), FLOOR_RECORDS_MOB.to_string());
        let customizer = Arc::new(ComposesUpTo {
            asked: AtomicUsize::new(0),
            refuses_from: AtomicUsize::new(usize::MAX),
        });
        runtime
            .set_agent_customizer(Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>))
            .await;
        match seat {
            Some(session) => {
                register_live(&runtime, &core.core, spec(identity), 0, session.clone())
                    .await
                    .expect("registered live");
                runtime
                    .materialize(identity)
                    .await
                    .expect("the member is built");
            }
            None => {
                runtime
                    .register(spec(identity))
                    .await
                    .expect("the identity registers");
            }
        }
        Self {
            asked_before: customizer.asked.load(Ordering::SeqCst),
            runtime,
            registry,
            customizer,
        }
    }

    /// The floor's step of a `meta/compact_member` call for `identity`: the
    /// maintenance rebuild of the member as it stands that names
    /// [`rebuild_floor`], for the call `operation-1`, over the process's
    /// registry.
    async fn floor_step(
        &self,
        identity: &AgentIdentity,
    ) -> Result<(SessionId, CapturedIncarnation), CompactionRebuildError> {
        let expected = self
            .runtime
            .capture_incarnation(identity)
            .await
            .expect("the member's incarnation reads");
        self.runtime
            .rebuild_compaction_owner(
                identity,
                &expected,
                None,
                crate::identity_first::bridge::CompactionFloorChange {
                    registry: &self.registry,
                    operation_id: "operation-1",
                    floor: Some(rebuild_floor()),
                },
            )
            .await
    }

    /// [`Self::floor_step`], carried out: the member's successor holds the
    /// seat on `session` with the floor. Core journals that seat in the
    /// step. The double's one-step successor records what it was asked for
    /// and journals nothing, so the seat is journaled here, as Core's
    /// rotation onto the member's own session journals it: a process that
    /// follows this one reads the journal for it.
    async fn seat_the_floor_and_journal_the_seat(
        &self,
        core: &SeatCore,
        identity: &AgentIdentity,
        session: &SessionId,
    ) {
        self.floor_step(identity)
            .await
            .expect("the floor's step seats the member's successor with the floor");
        let generation = core
            .next_generation(identity)
            .expect("Core's history reads");
        rotate_live(
            &core.core,
            identity,
            &spec(identity).profile,
            generation,
            Some(session.clone()),
        )
        .expect("Core journals the successor's seat");
    }

    /// What a row reads once the process has delivered ([`FloorFacts`]).
    async fn facts(
        &self,
        core: &SeatCore,
        records: &Arc<dyn crate::runtime::PersistentMetadataStore>,
        identity: &AgentIdentity,
    ) -> FloorFacts {
        let listed = listed_floor_records(records).await.len();
        (
            lock(&core.successors)
                .iter()
                .map(|(_, _, floor)| *floor)
                .collect(),
            self.registry.owed_removal(identity),
            self.customizer.asked.load(Ordering::SeqCst) - self.asked_before,
            listed,
            lock(&core.delivered).len(),
        )
    }
}

/// A compaction floor outlives the process that put it on a seat: Core
/// journals the floor with the seat, and the registry that owes its removal
/// is kept in memory. Here a process takes the floor's step of a
/// `meta/compact_member` call, so that the member's successor holds the
/// seat with the floor, and stops before the floor comes off. The step
/// recorded the floor in the identity records' store before it asked Core:
/// the store lists one record, for the identity, the floor and the call,
/// with the generation of the seat the step found and the head of Core's
/// journal as the step read it.
/// The next process over the same Core and the same store owes nothing
/// before it delivers. Its first delivery reads the record, owes the
/// removal and makes it as an owed removal is made at a delivery: the host
/// composes one build, Core is asked for a same-session successor with no
/// floor, the registry owes nothing any more, the store lists no record,
/// and the delivery is admitted.
///
/// RED before the runtime recorded the floor: the store listed no record
/// after the step.
#[tokio::test]
async fn a_compaction_floor_a_stopped_process_left_is_taken_off_at_the_next_process_first_delivery()
{
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());

    // A process seats the member's successor with the floor, and stops
    // before the floor comes off.
    let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
    let head_before_the_step = core.core.journal_head().expect("the head reads").cursor;
    stopped
        .seat_the_floor_and_journal_the_seat(&core, &alice, &session)
        .await;
    let recorded = listed_floor_records(&records)
        .await
        .into_iter()
        .map(|record| {
            (
                record.identity,
                record.floor,
                record.operation_id,
                record.generation,
                record.asked_after,
            )
        })
        .collect::<Vec<_>>();
    let floored = (
        alice.as_str().to_string(),
        rebuild_floor(),
        "operation-1".to_string(),
        Some(0),
        Some(head_before_the_step),
    );
    assert_eq!(
        recorded,
        vec![floored],
        "(identity, floor, operation, the generation of the seat the step found, the head of \
         Core's journal the step read before it asked Core) of each record the store lists \
         after the floor's step"
    );
    drop(stopped);

    // The next process over the same Core and the same record store.
    let next = FloorProcess::start(&core, &records, &alice, None).await;
    assert_eq!(
        next.registry.owed_removal(&alice),
        None,
        "the next process's registry owes nothing before it delivers"
    );
    next.runtime
        .send(&alice, &text("the first delivery after the restart"))
        .await
        .expect("the delivery is admitted");

    let floor_then_removal = vec![Some(Some(rebuild_floor())), Some(None)];
    assert_eq!(
        next.facts(&core, &records, &alice).await,
        (floor_then_removal, None, 1, 0, 1),
        "(the floor change of each successor Core was asked for, in order: the stopped \
         process's floor, then its removal; the removal the next process's registry owes; the \
         builds the next process's host was asked for; the records the store lists; the \
         deliveries Core admitted) after the next process's first delivery"
    );
}

/// A record whose step never reached Core names a floor that no seat
/// carries: a process recorded the floor and stopped before it asked Core
/// for the step. The record keeps the head of Core's journal that process
/// read before the step, and the journal holds nothing of the step after
/// that head: no seat of the member, and no start of a retirement of its
/// incarnation. The next process's first delivery reads the record and
/// drops it: its registry owes nothing, the host is asked for no build,
/// Core is asked for no successor, the store lists no record, and the
/// delivery is admitted.
///
/// RED before the runtime read the records: the record was still listed.
#[tokio::test]
async fn a_compaction_floor_record_whose_step_never_reached_core_is_dropped_with_nothing_asked() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());

    // A process built the member, recorded a floor with the journal's head
    // as it stands now, and stopped before it asked Core for the step.
    let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
    let head = core.core.journal_head().expect("the head reads").cursor;
    seed_floor_record(&records, &alice, 0, Some(head)).await;
    drop(stopped);

    let next = FloorProcess::start(&core, &records, &alice, None).await;
    next.runtime
        .send(&alice, &text("the first delivery after the restart"))
        .await
        .expect("the delivery is admitted");

    assert_eq!(
        next.facts(&core, &records, &alice).await,
        (Vec::new(), None, 0, 0, 1),
        "(the floor change of each successor Core was asked for, the removal the next \
         process's registry owes, the builds its host was asked for, the records the store \
         lists, the deliveries Core admitted) after the next process's first delivery"
    );
}

/// What a process that follows a stopped one reads after its first delivery
/// and after its second, over a record the stopped process left for a
/// member whose seat carries no floor. The record keeps the head of Core's
/// journal as it stood before Core seated the member (`keeps_a_head`), or
/// no head.
async fn two_deliveries_after_a_floor_record(keeps_a_head: bool) -> (FloorFacts, FloorFacts) {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let before_the_seat = core.core.journal_head().expect("the head reads").cursor;
    let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
    seed_floor_record(&records, &alice, 0, keeps_a_head.then_some(before_the_seat)).await;
    drop(stopped);

    let next = FloorProcess::start(&core, &records, &alice, None).await;
    next.runtime
        .send(&alice, &text("first"))
        .await
        .expect("the first delivery is admitted");
    let after_the_first = next.facts(&core, &records, &alice).await;
    next.runtime
        .send(&alice, &text("second"))
        .await
        .expect("the second delivery is admitted");
    (after_the_first, next.facts(&core, &records, &alice).await)
}

/// A record whose step may have reached Core costs one seat without a
/// floor. Two records a stopped process left for a member whose seat
/// carries no floor, each over a Core, a store and processes of its own:
///
/// - a record that keeps no head of Core's journal (the process stopped
///   between the record and a step whose reach cannot be read);
/// - a record that keeps a head after which Core's journal holds a seat of
///   the member (here the head read before Core seated the member), as a
///   process leaves it that stopped after the floor came off and before
///   the record was removed.
///
/// For both the next process owes the removal. Its first delivery asks the
/// host for one build and Core for one same-session successor with no
/// floor, so the seat's threshold stays the role's, and the record goes.
/// Its second delivery asks for nothing more. Both are admitted.
///
/// RED before the runtime read the records: Core was asked for no
/// successor, and the record was still listed.
#[tokio::test]
async fn a_compaction_floor_record_whose_step_may_have_reached_core_costs_one_seat_without_a_floor()
{
    // One successor asked with no floor, nothing owed any more, one build,
    // no record, and the deliveries admitted so far.
    fn one_removal(deliveries: usize) -> FloorFacts {
        (vec![Some(None)], None, 1, 0, deliveries)
    }

    let mut read = Vec::new();
    for (record, keeps_a_head) in [("no head", false), ("a head before the seat", true)] {
        let deliveries = two_deliveries_after_a_floor_record(keeps_a_head).await;
        read.push((record, deliveries));
    }

    assert_eq!(
        read,
        [
            ("no head", (one_removal(1), one_removal(2))),
            ("a head before the seat", (one_removal(1), one_removal(2))),
        ],
        "(what the record keeps of Core's journal, ((the floor change of each successor Core \
         was asked for, the removal the next process's registry owes, the builds its host was \
         asked for, the records the store lists, the deliveries Core admitted) after the next \
         process's first delivery, the same after its second))"
    );
}

/// A record whose step started the retirement that seats the member's
/// successor owes the removal before Core journals that seat. A process
/// recorded a floor for the member's incarnation with the head of Core's
/// journal and asked Core for the step; Core journaled the start of the
/// retirement that carries out the rotation onto the member's session, and
/// the process stopped before the successor was seated. Core finishes that
/// retirement with the successor it recorded, floor included. The next
/// process reads the records a stopped process left: Core's journal holds
/// no seat of the member after the record's head, the removal is owed all
/// the same, and the store still lists the record.
///
/// A retirement of the incarnation that carries out no rotation is no fact
/// of the floor's step, and no successor of it is seated with the floor:
/// over a Core, a store and processes of their own, the record is dropped
/// and nothing is owed.
///
/// RED while the read asked Core's journal for a seat alone: the record of
/// the rotation was dropped, and nothing was owed. The record here is the
/// one the process's own step wrote, so the row is red too when the step
/// writes no generation into its record: the read then has no incarnation
/// to ask the journal about.
#[tokio::test]
async fn a_compaction_floor_record_whose_step_started_a_rotation_owes_the_removal_before_any_seat()
{
    let mut read = Vec::new();
    for (retirement, rotation) in [
        (
            "a rotation onto the member's session",
            Some(meerkat_mob::RotationTarget::SameSession),
        ),
        ("no rotation", None),
    ] {
        let alice = identity("personal:alice");
        let session = SessionId::new();
        let core = floor_record_core();
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::InMemoryMetadataStore::new());

        // A process built the member and took the floor's step, which
        // recorded the floor: the generation of the seat and the head of
        // the journal in the record are the step's own. The double's
        // successor journals nothing, so what Core journals of the step is
        // the start of the retirement of the member's incarnation alone,
        // and the process stopped there.
        let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
        let live = core
            .core
            .live_member(&alice)
            .expect("Core's member reads")
            .expect("Core holds the member");
        stopped
            .floor_step(&alice)
            .await
            .expect("the floor's step is asked of Core");
        core.core.start_retirement(&live.agent_runtime_id, rotation);
        drop(stopped);

        let next = FloorProcess::start(&core, &records, &alice, None).await;
        next.runtime
            .owe_recorded_compaction_floors(&next.registry)
            .await;
        read.push((
            retirement,
            next.registry.owed_removal(&alice),
            listed_floor_records(&records).await.len(),
        ));
    }

    assert_eq!(
        read,
        [
            (
                "a rotation onto the member's session",
                Some(rebuild_floor()),
                1
            ),
            ("no rotation", None, 0),
        ],
        "(what the retirement Core started after the record's head carries out, the removal the \
         next process's registry owes once it has read the records, the records the store lists)"
    );
}

/// A record that names another incarnation of the mob owes nothing: the mob
/// was destroyed and created again since the record was written, and no
/// seat of the mob that runs now carries that floor. Two records a stopped
/// process left for a member, each over a Core, a store and processes of
/// its own. Both keep a head of Core's journal after which the journal
/// holds a seat of the member (the head read before Core seated it), so by
/// the journal alone each would owe the removal:
///
/// - a record that names the incarnation of the mob Core's journal has;
/// - a record that names another one.
///
/// The first costs one seat without a floor at the next process's first
/// delivery, as any record whose step may have reached Core does. The
/// second is dropped: the host is asked for no build, Core for no
/// successor, the registry owes nothing and the store lists no record. Both
/// deliveries are admitted.
///
/// RED when the read does not compare the record's incarnation with the
/// mob's: the second record costs a seat too.
#[tokio::test]
async fn a_compaction_floor_record_of_another_incarnation_of_the_mob_is_dropped_with_nothing_asked()
{
    let mut read = Vec::new();
    for (names, another) in [
        ("the mob's incarnation", false),
        ("another incarnation", true),
    ] {
        let alice = identity("personal:alice");
        let session = SessionId::new();
        let core = floor_record_core();
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::InMemoryMetadataStore::new());
        let before_the_seat = core.core.journal_head().expect("the head reads");
        let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
        let incarnation = if another {
            format!("{}-of-an-earlier-life", before_the_seat.incarnation)
        } else {
            before_the_seat.incarnation.clone()
        };
        seed_floor_record_of(
            &records,
            &alice,
            0,
            Some(before_the_seat.cursor),
            Some(incarnation),
        )
        .await;
        drop(stopped);

        let next = FloorProcess::start(&core, &records, &alice, None).await;
        next.runtime
            .send(&alice, &text("the first delivery after the restart"))
            .await
            .expect("the delivery is admitted");
        read.push((names, next.facts(&core, &records, &alice).await));
    }

    assert_eq!(
        read,
        [
            ("the mob's incarnation", (vec![Some(None)], None, 1, 0, 1)),
            ("another incarnation", (Vec::new(), None, 0, 0, 1)),
        ],
        "(the incarnation of the mob the record names, (the floor change of each successor \
         Core was asked for, the removal the next process's registry owes, the builds its host \
         was asked for, the records the store lists, the deliveries Core admitted) after the \
         next process's first delivery)"
    );
}

/// A record store that implements the required methods of its trait alone
/// keeps no compaction floor record: it answers that it keeps none, and the
/// floor's step goes on. A process that stops with its floor on the seat
/// leaves no record in such a store, so the next process reads none: its
/// first delivery asks the host for no build and Core for no successor, and
/// the floor stays on the seat, as it did before the records, until a later
/// seat is made without it.
///
/// Not red before this change: it pins what stays for a store without the
/// compaction floor methods.
#[tokio::test]
async fn a_store_without_the_floor_methods_forgets_a_floor_at_a_restart() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    // A store that implements the required methods of its trait alone.
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(RotationReadsFail::default());

    let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
    stopped
        .seat_the_floor_and_journal_the_seat(&core, &alice, &session)
        .await;
    assert!(
        listed_floor_records(&records).await.is_empty(),
        "the store lists no record after the floor's step"
    );
    drop(stopped);

    let next = FloorProcess::start(&core, &records, &alice, None).await;
    next.runtime
        .send(&alice, &text("the first delivery after the restart"))
        .await
        .expect("the delivery is admitted");

    assert_eq!(
        next.facts(&core, &records, &alice).await,
        (vec![Some(Some(rebuild_floor()))], None, 0, 0, 1),
        "(the floor change of each successor Core was asked for: the stopped process's floor \
         alone; the removal the next process's registry owes; the builds its host was asked \
         for; the records the store lists; the deliveries Core admitted) after the next \
         process's first delivery"
    );
}

/// What a method of a record store answers.
type StoreResult<T> = Result<T, crate::runtime::MetadataStoreError>;

/// A record store with a fault in its compaction floor records: the write
/// of a record fails (`writes_fail`), or the list of the records does
/// (`lists_fail`, which a row can clear). Without its fault a compaction
/// floor method is an in-memory store's, and so is every required method.
#[derive(Default)]
struct FloorRecordFaults {
    inner: crate::runtime::InMemoryMetadataStore,
    writes_fail: bool,
    lists_fail: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl crate::runtime::PersistentMetadataStore for FloorRecordFaults {
    async fn get_subscription_cursor(&self, mob_id: &str) -> StoreResult<Option<u64>> {
        self.inner.get_subscription_cursor(mob_id).await
    }

    async fn set_subscription_cursor(&self, mob_id: &str, cursor: u64) -> StoreResult<()> {
        self.inner.set_subscription_cursor(mob_id, cursor).await
    }

    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> StoreResult<Option<crate::runtime::IdentityToolRecord>> {
        self.inner.identity_tool_record(mob_id, identity).await
    }

    async fn set_identity_tool_record(
        &self,
        record: &crate::runtime::IdentityToolRecord,
    ) -> StoreResult<()> {
        self.inner.set_identity_tool_record(record).await
    }

    async fn load_identity_rotation_intents(
        &self,
        mob_id: &str,
    ) -> StoreResult<Vec<crate::runtime::IdentityRotationIntent>> {
        self.inner.load_identity_rotation_intents(mob_id).await
    }

    async fn set_identity_rotation_intent(
        &self,
        intent: &crate::runtime::IdentityRotationIntent,
    ) -> StoreResult<()> {
        self.inner.set_identity_rotation_intent(intent).await
    }

    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> StoreResult<()> {
        self.inner
            .clear_identity_rotation_intent(mob_id, identity)
            .await
    }

    async fn set_compaction_floor_record(
        &self,
        record: &crate::runtime::CompactionFloorRecord,
    ) -> StoreResult<Option<crate::runtime::RecordRetention>> {
        if self.writes_fail {
            return Err(crate::runtime::MetadataStoreError::Io(
                "floor record writes fail".to_string(),
            ));
        }
        self.inner.set_compaction_floor_record(record).await
    }

    async fn clear_compaction_floor_record(&self, mob_id: &str, identity: &str) -> StoreResult<()> {
        self.inner
            .clear_compaction_floor_record(mob_id, identity)
            .await
    }

    async fn compaction_floor_records(
        &self,
        mob_id: &str,
    ) -> StoreResult<Vec<crate::runtime::CompactionFloorRecord>> {
        if self.lists_fail.load(Ordering::SeqCst) {
            return Err(crate::runtime::MetadataStoreError::Io(
                "floor record lists fail".to_string(),
            ));
        }
        self.inner.compaction_floor_records(mob_id).await
    }

    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> StoreResult<Option<crate::runtime::LifecycleProjectionCursor>> {
        self.inner.lifecycle_projection_cursor(mob_id).await
    }

    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &crate::runtime::LifecycleProjectionCursor,
    ) -> StoreResult<()> {
        self.inner.set_lifecycle_projection_cursor(cursor).await
    }

    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::runtime::LifecycleIntentKey,
    ) -> StoreResult<Option<crate::runtime::LifecycleEffectIntent>> {
        self.inner.lifecycle_effect_intent(mob_id, key).await
    }

    async fn set_lifecycle_effect_intent(
        &self,
        intent: &crate::runtime::LifecycleEffectIntent,
    ) -> StoreResult<()> {
        self.inner.set_lifecycle_effect_intent(intent).await
    }

    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::runtime::LifecycleIntentKey,
    ) -> StoreResult<()> {
        self.inner.clear_lifecycle_effect_intent(mob_id, key).await
    }

    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> StoreResult<Vec<crate::runtime::LifecycleEffectIntent>> {
        self.inner.lifecycle_effect_intents(mob_id).await
    }

    async fn record_lifecycle_effect_failure(
        &self,
        failure: &crate::runtime::LifecycleEffectFailure,
    ) -> StoreResult<()> {
        self.inner.record_lifecycle_effect_failure(failure).await
    }

    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> StoreResult<Vec<crate::runtime::LifecycleEffectFailure>> {
        self.inner
            .lifecycle_effect_failures(mob_id, skip, limit)
            .await
    }

    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> StoreResult<usize> {
        self.inner
            .prune_lifecycle_effect_failures(mob_id, keep)
            .await
    }

    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> StoreResult<crate::runtime::MobRecordsRelease> {
        self.inner.release_mob_records(mob_id).await
    }
}

/// A floor that cannot be recorded is not seated. The record is written
/// before Core is asked for the floor's step, and a store that fails the
/// write refuses the step: the step answers an error that says nothing was
/// asked of Core, Core was asked for no successor, and the call's registry
/// holds no floor for the identity. The member kept its seat, and its next
/// delivery is admitted.
///
/// RED before the runtime recorded the floor: the step went on, and Core
/// seated the successor with the floor.
#[tokio::test]
async fn a_compaction_floor_that_cannot_be_recorded_refuses_its_step_with_nothing_asked_of_core() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> = Arc::new(FloorRecordFaults {
        writes_fail: true,
        ..FloorRecordFaults::default()
    });
    let process = FloorProcess::start(&core, &records, &alice, Some(&session)).await;

    let refused = process.floor_step(&alice).await;

    let said = match &refused {
        Ok(_) => String::new(),
        Err(failure) => failure.error.to_string(),
    };
    assert_eq!(
        (
            said.contains("nothing was asked of Core"),
            lock(&core.successors).len(),
            process.registry.get(&alice),
        ),
        (true, 0, None),
        "(whether the step's error says that nothing was asked of Core, the successors Core was \
         asked for, the registry's floor for the identity); the step's error: {said:?}; the step \
         answered {refused:?}"
    );

    // The member kept its seat: its next delivery is admitted.
    process
        .runtime
        .send(&alice, &text("hello"))
        .await
        .expect("the member that kept its seat answers a delivery");
    assert_eq!(lock(&core.delivered).len(), 1, "one delivery");
}

/// A floor is not recorded, and not seated, while the records a stopped
/// process left cannot be read. A process writes a record of its own only
/// after it has read those: a read made later must never meet the record of
/// a step that is under way, whose first fact Core has not journaled yet,
/// and drop it. Here the store's list of the records fails: the floor's
/// step answers an error that says nothing was asked of Core, Core was
/// asked for no successor, the registry holds no floor for the identity,
/// and the store holds no record. Once the list reads again, the step is
/// carried out and the store lists its record.
///
/// RED before the step read the records first: the step went on with the
/// records unread, and Core seated the successor with the floor.
#[tokio::test]
async fn a_compaction_floor_is_not_recorded_while_a_stopped_processes_records_cannot_be_read() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let faults = Arc::new(FloorRecordFaults {
        lists_fail: std::sync::atomic::AtomicBool::new(true),
        ..FloorRecordFaults::default()
    });
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> = faults.clone();
    let process = FloorProcess::start(&core, &records, &alice, Some(&session)).await;

    let refused = process.floor_step(&alice).await;

    let said = match &refused {
        Ok(_) => String::new(),
        Err(failure) => failure.error.to_string(),
    };
    faults.lists_fail.store(false, Ordering::SeqCst);
    let listed = listed_floor_records(&records).await.len();
    assert_eq!(
        (
            said.contains("nothing was asked of Core"),
            lock(&core.successors).len(),
            process.registry.get(&alice),
            listed,
        ),
        (true, 0, None, 0),
        "(whether the step's error says that nothing was asked of Core, the successors Core was \
         asked for, the registry's floor for the identity, the records the store lists) while \
         the list of the records fails; the step's error: {said:?}; the step answered {refused:?}"
    );

    // The list reads again: the step is carried out, and its record is
    // listed.
    process
        .floor_step(&alice)
        .await
        .expect("the floor's step is carried out once the records read");
    let listed = listed_floor_records(&records).await.len();
    assert_eq!(
        (lock(&core.successors).len(), listed),
        (1, 1),
        "(the successors Core was asked for, the records the store lists) after the step that \
         follows a read of the records"
    );
}

/// A floor is not recorded over a removal a stopped process left owed. A
/// stopped process left a record for the member. The floor's step of a
/// process that has not read the records yet reads them itself: the removal
/// of the stopped process's floor is owed, and the step is refused with
/// nothing asked of Core, so that its own record does not replace the one
/// that is owed. The store still lists the stopped process's record, with
/// the head of Core's journal that process read. The member's next
/// delivery makes the removal, and the step after it is carried out.
///
/// RED before the step read the records first: the step went on, Core
/// seated the successor with the floor, and the step's record replaced the
/// stopped process's.
#[tokio::test]
async fn a_compaction_floor_is_not_recorded_over_a_removal_a_stopped_process_left_owed() {
    let alice = identity("personal:alice");
    let session = SessionId::new();
    let core = floor_record_core();
    let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let before_the_seat = core.core.journal_head().expect("the head reads").cursor;
    let stopped = FloorProcess::start(&core, &records, &alice, Some(&session)).await;
    seed_floor_record(&records, &alice, 0, Some(before_the_seat)).await;
    drop(stopped);
    // The heads of Core's journal the listed records keep.
    let listed_heads = async |records: &Arc<dyn crate::runtime::PersistentMetadataStore>| {
        listed_floor_records(records)
            .await
            .into_iter()
            .map(|record| record.asked_after)
            .collect::<Vec<_>>()
    };

    let next = FloorProcess::start(&core, &records, &alice, None).await;
    let refused = next.floor_step(&alice).await;

    let said = match &refused {
        Ok(_) => String::new(),
        Err(failure) => failure.error.to_string(),
    };
    let heads = listed_heads(&records).await;
    assert_eq!(
        (
            said.contains("nothing was asked of Core"),
            lock(&core.successors).len(),
            next.registry.owed_removal(&alice),
            heads,
        ),
        (true, 0, Some(rebuild_floor()), vec![Some(before_the_seat)]),
        "(whether the step's error says that nothing was asked of Core, the successors Core was \
         asked for, the removal the registry owes, the head each listed record keeps) after the \
         step of a process that had not read the records; the step's error: {said:?}; the step \
         answered {refused:?}"
    );

    // The member's next delivery makes the removal that is owed, and the
    // step after it is carried out.
    next.runtime
        .send(&alice, &text("the delivery that makes the removal"))
        .await
        .expect("the delivery is admitted");
    next.floor_step(&alice)
        .await
        .expect("the floor's step is carried out once nothing is owed");
    let removal_then_floor = vec![Some(None), Some(Some(rebuild_floor()))];
    let listed = listed_floor_records(&records).await.len();
    assert_eq!(
        (
            lock(&core.successors)
                .iter()
                .map(|(_, _, floor)| *floor)
                .collect::<Vec<_>>(),
            next.registry.owed_removal(&alice),
            listed,
        ),
        (removal_then_floor, None, 1),
        "(the floor change of each successor Core was asked for: the removal, then the step's \
         floor; the removal the registry owes; the records the store lists)"
    );
}

/// A maintenance rebuild that names a compaction floor, for a member no
/// one-step successor serves, whose wake answers on another session than
/// the one the rebuild captured (scripted: the declaration's seat binds a
/// session of its own): the step retires the member, and the wake's
/// declaration seats the identity, with the call's floor, and wakes it. The
/// rebuild did not keep the session it captured, which it answers, and the
/// member it left awake would carry the floor. The rebuild retires that
/// member, as its first step retired the one before it, the registry entry
/// goes, and the identity is seated again at once, without the floor.
///
/// RED when the rebuild retires the member and stops there: Core holds no
/// member.
#[tokio::test]
async fn a_floor_rebuild_that_wakes_the_member_on_another_session_seats_it_again() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        seats_on_another_session: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    let registry = crate::identity_first::CompactionFloorRegistry::default();

    let failure = rebuild_with_a_floor(&runtime, &alice, &registry)
        .await
        .expect_err("the rebuild did not keep the captured session");

    // The member registered at generation 0; the rebuild's wake seated the
    // identity at generation 1, with the floor; the seat after the retire
    // is generation 2.
    assert_eq!(
        (
            matches!(
                failure.error,
                IdentityRuntimeError::PostAdmissionSuperseded { .. }
            ),
            core.core
                .live_member_scope(&alice)
                .expect("Core's member scope reads")
                .map(|scope| scope.generation()),
            registry.get(&alice),
            failure.floor_left_on_seat.is_some(),
        ),
        (true, Some(meerkat_mob::Generation::new(2)), None, false),
        "(whether the answer is the session the rebuild did not keep, the generation of the \
         member Core holds, the registry's floor, whether the answer says the floor was left): \
         {failure:?}"
    );
}

/// The same rebuild when Core refuses the retire that would take the floor
/// off the member it woke on another session (as it refuses the retire of a
/// member whose runtime holds work): the answer says the floor is still on
/// the member's seat, with the refusal, Core holds the member as it was,
/// and the registry entry is kept, for a later call to finish the removal.
///
/// RED when the rebuild answers the other session with no word of the
/// floor: the answer names none and the registry entry is gone.
#[tokio::test]
async fn a_floor_rebuild_that_cannot_retire_the_member_it_woke_on_another_session_says_so() {
    let alice = identity("personal:alice");
    let core = Arc::new(SeatCore {
        seats_on_another_session: true,
        ..SeatCore::default()
    });
    let runtime = runtime_over(None, &core);
    register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
        .await
        .expect("registered live");
    runtime
        .materialize(&alice)
        .await
        .expect("the member is built");
    let registry = crate::identity_first::CompactionFloorRegistry::default();
    // Core carries the first step's retire out and refuses the next one.
    let (reached, retired) = oneshot::channel();
    let (release, released) = oneshot::channel();
    *lock(&core.retire_gate) = Some((reached, released));

    let (failure, ()) = tokio::join!(rebuild_with_a_floor(&runtime, &alice, &registry), async {
        retired
            .await
            .expect("Core retired the member for the first step");
        core.refuse_next_retires.store(1, Ordering::SeqCst);
        release
            .send(())
            .expect("the first step's retire is released");
    });
    let failure = failure.expect_err("the rebuild did not keep the captured session");

    assert_eq!(
        (
            matches!(
                failure.error,
                IdentityRuntimeError::PostAdmissionSuperseded { .. }
            ),
            core.core
                .live_member(&alice)
                .expect("Core's live member reads")
                .is_some(),
            registry.get(&alice),
            failure.floor_left_on_seat.is_some(),
        ),
        (true, true, Some(rebuild_floor()), true),
        "(whether the answer is the session the rebuild did not keep, whether Core still holds \
         the member, the registry's floor, whether the answer says the floor was left): \
         {failure:?}"
    );
}

/// How Core holds the member after the first step of a floor rebuild
/// answered an error, as the row below scripts it.
#[derive(Debug, Clone, Copy)]
enum StandingAfterFailedStep {
    /// The retirement that seats the successor started and recorded its
    /// rotation, and did not settle: the member reads retiring.
    Retiring,
    /// The step was refused, typed, before it started: the member is
    /// seated as the rebuild captured it.
    SeatedAsCaptured,
    /// The step committed and its answer was lost: the successor is seated
    /// at the next generation, with the floor.
    SeatedAtTheNextGeneration,
}

/// A maintenance rebuild that names a compaction floor and whose first step
/// Core answers with an error. What the rebuild owes is read off how Core
/// holds the member afterwards:
///
/// - retiring: the retirement that seats the successor started and
///   recorded its rotation, which a later re-drive finishes, seating the
///   successor with the floor. Nothing can be taken off now: the answer
///   says the floor may be on the member's seat, and the registry entry is
///   kept, for a later call to finish the removal. No step is asked, and
///   the record the step wrote stays in the identity records' store: its
///   entry still owes the removal, and a process that follows this one
///   reads it;
/// - seated as captured: a typed refusal before the step started. Nothing
///   was seated: the answer is plain, with no entry, no step is asked, and
///   the record the step wrote is removed;
/// - seated at the next generation: the step committed, and the successor
///   holds the seat with the floor, as after a failed wake. The step is
///   asked again with no floor, the answer is plain, no entry stays and no
///   record stays.
///
/// RED when every failure of the first step is answered plainly (the
/// retiring member's answer names no floor and leaves no entry), and when
/// a successor seated at the next generation is answered like the retiring
/// one, with the floor left and no step asked. RED too when the record of
/// the retiring member is removed although its entry still owes the
/// removal, and when a step that was refused before it started leaves its
/// record in the store.
#[tokio::test]
async fn a_floor_rebuild_whose_first_step_fails_settles_by_how_core_holds_the_member() {
    let alice = identity("personal:alice");
    let mut answers = Vec::new();
    for standing in [
        StandingAfterFailedStep::Retiring,
        StandingAfterFailedStep::SeatedAsCaptured,
        StandingAfterFailedStep::SeatedAtTheNextGeneration,
    ] {
        let core = Arc::new(SeatCore {
            one_step_successor: true,
            ..SeatCore::default()
        });
        let runtime = runtime_over(None, &core);
        let records: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::InMemoryMetadataStore::new());
        runtime.set_identity_records(Arc::clone(&records), FLOOR_RECORDS_MOB.to_string());
        register_live(&runtime, &core.core, spec(&alice), 0, SessionId::new())
            .await
            .expect("registered live");
        runtime
            .materialize(&alice)
            .await
            .expect("the member is built");
        match standing {
            StandingAfterFailedStep::Retiring => {
                *lock(&core.successor_failure) = Some(BridgeError::Mob(
                    "the retirement started and did not settle in its time".to_string(),
                ));
            }
            StandingAfterFailedStep::SeatedAsCaptured => {
                *lock(&core.successor_failure) = Some(BridgeError::RotationRefused {
                    identity: member_id(&alice),
                    detail: "another lifecycle operation of the member is pending".to_string(),
                });
            }
            StandingAfterFailedStep::SeatedAtTheNextGeneration => {
                *lock(&core.successor_seated_then_fails) = Some(BridgeError::Mob(
                    "the step's answer was lost after it committed".to_string(),
                ));
            }
        }
        let registry = crate::identity_first::CompactionFloorRegistry::default();

        let failure = rebuild_with_a_floor(&runtime, &alice, &registry)
            .await
            .expect_err("Core fails the first step");

        let removal_asked = lock(&core.successors)
            .iter()
            .any(|(_, _, floor)| *floor == Some(None));
        let recorded = listed_floor_records(&records).await.len();
        answers.push((
            format!("{standing:?}"),
            failure.floor_left_on_seat.is_some(),
            registry.get(&alice),
            removal_asked,
            recorded,
        ));
    }

    assert_eq!(
        answers,
        [
            (
                "Retiring".to_string(),
                true,
                Some(rebuild_floor()),
                false,
                1
            ),
            ("SeatedAsCaptured".to_string(), false, None, false, 0),
            (
                "SeatedAtTheNextGeneration".to_string(),
                false,
                None,
                true,
                0
            ),
        ],
        "(how Core holds the member after the failed step, whether the answer says the floor \
         may be seated, the registry's floor, whether the step was asked again with no floor, \
         how many records of the floor the store lists)"
    );
}
