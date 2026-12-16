//! The declared apply ([`MobHandle::apply_declared_roster`]): a host's
//! declarative roster of identity entries, decided by MobMachine
//! (`DeclareIdentityEntry`, `SealDeclaredRoster`) and realized with the mob's
//! own steps. The rows cover the seal that unlists, the typed answer per
//! identity, the role hold, the runtime-mode restamp, held creation and
//! placed identities, first-boot requests, the revival of an unlisted
//! identity on its archived session (and the two causes it can fail for),
//! the candidate composition, the unchanged roster that writes nothing, the
//! declaration of an identity's lifecycle facts only, the legacy members a
//! roster adopts or retires without adopting them, and the rollback rows.
//! They run on the combined candidate: the machine, the actor, the journal
//! and the replay together.

use super::identity_entry_rows::{predating_reader_journal, write_rollback_fixture};
use super::member_wake_rows::refused_for_build_preparation_retry;
use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::actor::member_wake::MemberWakeFailure;
use crate::runtime::dormant_seat::fresh_seat_session_id;
use crate::runtime::{
    DECLARED_APPLY_CHUNK, DeclaredBuild, DeclaredEntry, DeclaredEntryOutcome, DeclaredEntryPreview,
    DeclaredEntryRefusal, DeclaredEntryVerdict, DeclaredResume, DeclaredRoster,
    DeclaredRosterOutcome, DeclaredRosterPreview, DormantSeatOutcome, EntryStanding,
    FirstBootRequest, HistoryUnavailable, HostPreparationCause, IDENTITY_ENTRY_PAGE_MAX,
    IdentityEntryRead, MemberIdentityManagement, MemberLifecycleEvent, MemberRetirementCause,
    MobCompositionAuthority, MobJournalCursor, NotAdoptedReason, UnlistedEntryOutcome,
    UnseatedEntryCause,
};

const STEP: Duration = Duration::from_mins(1);

fn id(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

fn dsl_id(name: &str) -> dsl::AgentIdentity {
    dsl::AgentIdentity::from_domain(&id(name))
}

/// A spec of `name` under `role`, with `runtime_mode`.
fn spec_as(name: &str, role: &str, runtime_mode: crate::MobRuntimeMode) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new(role, id(name));
    spec.runtime_mode = Some(runtime_mode);
    spec
}

/// A turn-driven worker spec: it owes no kickoff, so the apply seats it
/// Dormant.
fn worker_spec(name: &str) -> SpawnMemberSpec {
    spec_as(name, "worker", crate::MobRuntimeMode::TurnDriven)
}

/// `name` declared as a turn-driven worker.
fn declared(name: &str) -> DeclaredEntry {
    DeclaredEntry::new(worker_spec(name))
}

/// `name` declared under `role`, with `runtime_mode`.
fn declared_as(name: &str, role: &str, runtime_mode: crate::MobRuntimeMode) -> DeclaredEntry {
    DeclaredEntry::new(spec_as(name, role, runtime_mode))
}

/// `name` declared as a turn-driven worker, with its lifecycle facts only.
fn declared_facts_only(name: &str) -> DeclaredEntry {
    declared(name).with_build(DeclaredBuild::FactsOnly)
}

/// `spec` labelled, as a legacy host labels its members, with the identity
/// it names.
fn labelled(mut spec: SpawnMemberSpec, identity: &str) -> SpawnMemberSpec {
    spec.labels = Some(BTreeMap::from([(
        crate::runtime::identity_entry::LEGACY_IDENTITY_LABEL.to_string(),
        identity.to_string(),
    )]));
    spec
}

/// `worker_spec(name)` labelled, as a legacy host labels its members, with
/// the identity it names.
fn identity_labelled(name: &str, identity: &str) -> SpawnMemberSpec {
    labelled(worker_spec(name), identity)
}

/// `worker_spec(name)` with the durable-identity continuity marker, as a
/// legacy host spawned the members it held under their identities.
fn durably_marked(mut spec: SpawnMemberSpec) -> SpawnMemberSpec {
    spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
        continuity_key: spec.identity.to_string(),
    };
    spec
}

/// A complete roster that lists no identity.
fn empty_roster() -> DeclaredRoster {
    DeclaredRoster::complete(Vec::<DeclaredEntry>::new())
}

/// `name`'s answer in `outcome`.
fn answer<'a>(outcome: &'a DeclaredRosterOutcome, name: &str) -> &'a DeclaredEntryOutcome {
    outcome
        .entries
        .get(&id(name))
        .unwrap_or_else(|| panic!("{name} is answered: {outcome:?}"))
}

/// The session `name`'s answer seated it on, with the answer's notice, when
/// the answer is a seat.
fn seated_on(
    outcome: &DeclaredRosterOutcome,
    name: &str,
) -> Option<(SessionId, Option<HistoryUnavailable>)> {
    match answer(outcome, name) {
        DeclaredEntryOutcome::Seated {
            session_id,
            history_unavailable,
        } => Some((session_id.clone(), history_unavailable.clone())),
        _ => None,
    }
}

/// The cause each `MemberRetirementStarted` row of `journal` records, by
/// member, in journal order.
fn retirement_causes(journal: &[MobEvent]) -> Vec<(AgentIdentity, Option<MemberRetirementCause>)> {
    journal
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberRetirementStarted { agent_identity, .. } => {
                Some((agent_identity.clone(), event.kind.retirement_cause()))
            }
            _ => None,
        })
        .collect()
}

/// A running mob over the mock durable session service and in-memory
/// storage, with session-scoped member comms identities. A restart resumes
/// the same storage, or a copy of it, over a cold-restarted session service.
struct ApplyMob {
    keys: tempfile::TempDir,
    storage: MobStorage,
    handle: MobHandle,
    service: Arc<MockSessionService>,
    /// The host's build preparer and the mob's wake retry backoff, at
    /// every start, when set.
    preparer: Option<(Arc<dyn crate::runtime::MemberBuildPreparer>, Duration)>,
}

impl ApplyMob {
    async fn new(label: &str) -> Self {
        Self::host_pending(label, &[]).await
    }

    /// A new mob whose host owes the first-boot preparation of every
    /// identity of `pending` ([`MobBuilder::with_host_pending_members`]).
    async fn host_pending(label: &str, pending: &[&str]) -> Self {
        Self::created(label, pending, None).await
    }

    /// [`Self::new`], with the host's build `preparer` and the mob's wake
    /// retry backoff at `backoff`, at this start and every restart.
    async fn with_preparer(
        label: &str,
        preparer: Arc<dyn crate::runtime::MemberBuildPreparer>,
        backoff: Duration,
    ) -> Self {
        Self::created(label, &[], Some((preparer, backoff))).await
    }

    async fn created(
        label: &str,
        pending: &[&str],
        preparer: Option<(Arc<dyn crate::runtime::MemberBuildPreparer>, Duration)>,
    ) -> Self {
        let keys = tempfile::tempdir().expect("a comms identity root");
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let mut builder = MobBuilder::new(
            with_unique_mob_id(sample_definition(), label),
            storage.clone(),
        )
        .with_session_service(service.clone())
        .with_member_comms_identity_root(keys.path())
        .with_host_pending_members(pending.iter().copied().map(id));
        if let Some((preparer, backoff)) = &preparer {
            builder = builder
                .with_member_build_preparer(preparer.clone())
                .with_member_wake_retry_backoff(*backoff, *backoff);
        }
        let handle = builder.create().await.expect("create the mob");
        Self {
            keys,
            storage,
            handle,
            service,
            preparer,
        }
    }

    /// A new mob that also reaches peers outside it: its definition names an
    /// external backend and its owner bridge session may create sessions, so
    /// a spec bound to a peer's endpoint spawns a member bound to no session.
    /// Answers the owner bridge session such a spawn names.
    async fn with_external_peers(label: &str) -> (Self, SessionId) {
        let keys = tempfile::tempdir().expect("a comms identity root");
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let owner_bridge_session_id = SessionId::new();
        let handle = MobBuilder::new(
            with_unique_mob_id(sample_definition_with_external_backend(), label),
            storage.clone(),
        )
        .with_session_service(service.clone())
        .with_member_comms_identity_root(keys.path())
        .with_owner_bridge_session_create_authority(owner_bridge_session_id.clone(), false, false)
        .create()
        .await
        .expect("create the mob");
        (
            Self {
                keys,
                storage,
                handle,
                service,
                preparer: None,
            },
            owner_bridge_session_id,
        )
    }

    /// Crash the mob, restart its session service and resume `storage` as
    /// the composition `authority`.
    async fn restart_into(&mut self, storage: MobStorage, authority: MobCompositionAuthority) {
        self.resume_into(storage, authority, &[]).await;
    }

    /// Crash the mob and resume its storage, authoritative, with the host
    /// owing the first-boot preparation of every identity of `pending`.
    async fn restart_host_pending(&mut self, pending: &[&str]) {
        let storage = self.storage.clone();
        self.resume_into(storage, MobCompositionAuthority::Authoritative, pending)
            .await;
    }

    /// Crash the mob, restart its session service and resume `storage` as
    /// the composition `authority`, with the host owing the first-boot
    /// preparation of every identity of `pending`.
    async fn resume_into(
        &mut self,
        storage: MobStorage,
        authority: MobCompositionAuthority,
        pending: &[&str],
    ) {
        let restarted = Arc::new(self.service.cold_restart_preserving_durable_state().await);
        let _ = restarted.enable_runtime_adapter();
        crash_stop_and_release_routes(self.handle.clone()).await;
        self.service = restarted;
        let mut builder = MobBuilder::for_resume(storage.clone())
            .with_session_service(self.service.clone())
            .with_member_comms_identity_root(self.keys.path())
            .with_composition_authority(authority)
            .with_host_pending_members(pending.iter().copied().map(id))
            .notify_orchestrator_on_resume(false);
        if let Some((preparer, backoff)) = &self.preparer {
            builder = builder
                .with_member_build_preparer(preparer.clone())
                .with_member_wake_retry_backoff(*backoff, *backoff);
        }
        self.handle = tokio::time::timeout(STEP, Box::pin(builder.resume()))
            .await
            .expect("the restart answers")
            .expect("the restart succeeds");
        self.storage = storage;
    }

    /// Crash the mob and resume its storage as the composition `authority`.
    async fn restart_as(&mut self, authority: MobCompositionAuthority) {
        let storage = self.storage.clone();
        self.restart_into(storage, authority).await;
    }

    /// Crash the mob and resume its storage, authoritative.
    async fn restart(&mut self) {
        self.restart_as(MobCompositionAuthority::Authoritative)
            .await;
    }

    /// Apply `roster`; the pass itself succeeds.
    async fn apply(&self, roster: DeclaredRoster) -> DeclaredRosterOutcome {
        tokio::time::timeout(STEP, self.handle.apply_declared_roster(roster))
            .await
            .expect("the apply answers")
            .expect("the apply runs")
    }

    /// Apply `roster` again, within one step, while `name`'s answer is
    /// deferred (a member step of its own still in flight): a deferred
    /// identity was left as it was, so the next apply decides it anew.
    async fn apply_settled(&self, roster: DeclaredRoster, name: &str) -> DeclaredRosterOutcome {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let outcome = self.apply(roster.clone()).await;
            if !matches!(
                answer(&outcome, name),
                DeclaredEntryOutcome::Deferred { .. }
            ) {
                return outcome;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{name} stayed deferred: {outcome:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn journal(&self) -> Vec<MobEvent> {
        self.storage
            .events
            .poll(0, usize::MAX)
            .await
            .expect("read the journal")
    }

    /// Wake `name`, which succeeds, and wait until MobMachine recorded the
    /// epoch of its registration (its routed binding landed), so a release
    /// of the woken member is honoured.
    async fn wake(&self, name: &str) {
        tokio::time::timeout(STEP, self.handle.ensure_member_live(&id(name)))
            .await
            .expect("the wake answers")
            .expect("the member wakes");
        let key = dsl_id(name);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let landed = tokio::time::timeout(
            STEP,
            state.wait_for(|state| {
                state
                    .member_materialization_epoch
                    .get(&key)
                    .is_some_and(Option::is_some)
            }),
        )
        .await;
        assert!(
            matches!(landed, Ok(Ok(_))),
            "the binding of {name}'s registration never landed"
        );
    }

    /// Wait, within one step, until `name` is materialized as `phase`.
    async fn reaches(&self, name: &str, phase: dsl::MemberMaterializationPhase) {
        let deadline = tokio::time::Instant::now() + STEP;
        while self.materialization(name) != Some(phase) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{name} never reached {phase:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn session(&self, name: &str) -> SessionId {
        self.handle
            .resolve_bridge_session_id(&id(name))
            .await
            .unwrap_or_else(|| panic!("{name} is bound to a session"))
    }

    async fn generation(&self, name: &str) -> Option<Generation> {
        self.handle
            .get_member(&id(name))
            .await
            .expect("roster read")
            .map(|entry| entry.generation)
    }

    async fn role(&self, name: &str) -> Option<ProfileName> {
        self.handle
            .get_member(&id(name))
            .await
            .expect("roster read")
            .map(|entry| entry.role)
    }

    async fn is_member(&self, name: &str) -> bool {
        self.handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id(name))
    }

    /// Where `name`'s identity entry stands, when it is one.
    fn standing(&self, name: &str) -> Option<EntryStanding> {
        match self
            .handle
            .identity_entry(&id(name))
            .expect("the entry read answers")
        {
            IdentityEntryRead::Entry(view) => Some(view.standing),
            IdentityEntryRead::NotAnEntry { .. }
            | IdentityEntryRead::Unreadable { .. }
            | IdentityEntryRead::Removed => None,
        }
    }

    /// The host preparation `name`'s entry owes, when it is an entry.
    fn host_preparation(&self, name: &str) -> Option<HostPreparationCause> {
        match self
            .handle
            .identity_entry(&id(name))
            .expect("the entry read answers")
        {
            IdentityEntryRead::Entry(view) => view.host_preparation,
            IdentityEntryRead::NotAnEntry { .. }
            | IdentityEntryRead::Unreadable { .. }
            | IdentityEntryRead::Removed => None,
        }
    }

    /// The host preparation MobMachine records `name` owing, whether or not
    /// it is an entry yet.
    fn preparation_owed(&self, name: &str) -> Option<dsl::HostPreparationCause> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_host_preparation_causes
            .get(&dsl_id(name))
            .copied()
    }

    /// A host's wake of `name`, refused `HostPreparationPending`, building
    /// nothing.
    async fn wake_refused_for_host_preparation(&self, name: &str) {
        let refused = tokio::time::timeout(STEP, self.handle.ensure_member_live(&id(name)))
            .await
            .expect("the wake answers");
        assert!(
            matches!(
                refused,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::HostPreparationPending,
                    ..
                })
            ),
            "{name}: {refused:?}"
        );
        assert_eq!(
            self.materialization(name),
            Some(dsl::MemberMaterializationPhase::Dormant),
            "a refused wake builds nothing"
        );
    }

    fn materialization(&self, name: &str) -> Option<dsl::MemberMaterializationPhase> {
        self.handle.member_materialization_for_test(&id(name))
    }

    /// The archived session MobMachine records for `name`.
    fn archived_record(&self, name: &str) -> Option<dsl::SessionId> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .identity_entry_archived_sessions
            .get(&dsl_id(name))
            .cloned()
    }

    /// Wait, within one step, until `name` is no member.
    async fn left(&self, name: &str) {
        let deadline = tokio::time::Instant::now() + STEP;
        while self.is_member(name).await {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{name} never left the roster"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Wait, within one step, until `name`'s retirement ended: MobMachine
    /// seats no incarnation of it, a retiring one included. (The roster's
    /// member list leaves a retiring member out as soon as its retirement
    /// starts.)
    async fn retirement_ended(&self, name: &str) {
        let key = dsl_id(name);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let ended = tokio::time::timeout(
            STEP,
            state.wait_for(|state| !state.identity_to_runtime.contains_key(&key)),
        )
        .await;
        assert!(
            matches!(ended, Ok(Ok(_))),
            "{name}'s retirement never ended"
        );
    }

    /// Every member lifecycle fact of the journal, from its first event.
    async fn lifecycle(&self) -> Vec<MemberLifecycleEvent> {
        let mut records = Vec::new();
        let mut after = MobJournalCursor::START;
        loop {
            let page = self
                .handle
                .member_lifecycle_events(after, IDENTITY_ENTRY_PAGE_MAX)
                .await
                .expect("the journal read answers");
            if page.next == after {
                return records;
            }
            records.extend(page.records.into_iter().map(|record| record.event));
            after = page.next;
        }
    }
}

/// A complete roster is the host's whole roster: its seal unlists every
/// Declared entry the roster does not list. An unlisted entry whose member
/// is seated is retired, its start row records the cause `Unlisted`, and
/// the end of the retirement ends the entry and records the session it
/// archived: here the member never woke, so its session is the one its seat
/// named and no build created, which has nothing to archive. A worker the
/// roster does not list is no entry and is never unlisted, and a listed
/// entry keeps its seat.
///
/// RED: let `SealDeclaredRosterSealed` mark every seated member the roster
/// does not list (iterate it over the seated members instead of the identity
/// entries, as the TLC mutant `seal_marks_worker` does): the worker is
/// retired as well. Drop the seal from the apply: the unlisted entry stays
/// seated and is answered nowhere. Report the unborn session's release as
/// the runtime walk classifies it (drop the unborn branch for
/// `RuntimeReleasedOnlyHostOwned` in `retirement_prepare_archive`): the
/// entry ends with no archived session recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unlisted_declared_member_is_retired_and_an_unlisted_worker_is_not() {
    let mob = ApplyMob::new("apply-unlisted").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("listed"),
            declared("unlisted"),
        ]))
        .await;
    for name in ["listed", "unlisted"] {
        assert!(
            matches!(seated_on(&seated, name), Some((_, None))),
            "{name} is seated: {seated:?}"
        );
    }
    let (unlisted_session, _) = seated_on(&seated, "unlisted").expect("the identity is seated");
    assert!(seated.unlisted.is_empty(), "{seated:?}");
    mob.handle
        .spawn_spec(worker_spec("worker"))
        .await
        .expect("spawn a worker");

    let sealed = mob
        .apply(DeclaredRoster::complete([declared("listed")]))
        .await;
    assert!(
        matches!(answer(&sealed, "listed"), DeclaredEntryOutcome::Kept),
        "{sealed:?}"
    );
    assert!(
        matches!(
            sealed.unlisted.get(&id("unlisted")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{sealed:?}"
    );
    assert_eq!(
        sealed.unlisted.len(),
        1,
        "only the entry is unlisted: {sealed:?}"
    );
    assert!(mob.is_member("worker").await, "a worker is never unlisted");
    assert!(mob.is_member("listed").await);
    assert!(
        !mob.is_member("unlisted").await,
        "the unlisted entry's member is retired"
    );
    assert_eq!(
        mob.standing("unlisted"),
        None,
        "the end of the unlisted retirement ends the entry"
    );
    assert_eq!(
        mob.archived_record("unlisted"),
        Some(dsl::SessionId::from_domain(&unlisted_session)),
        "and records the identity's session, which no build created: its archive had nothing \
         to archive"
    );
    assert!(matches!(
        mob.standing("listed"),
        Some(EntryStanding::Seated(_))
    ));
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("unlisted"), Some(MemberRetirementCause::Unlisted))],
        "one retirement, and its start row records the cause"
    );

    let again = mob
        .apply(DeclaredRoster::complete([declared("listed")]))
        .await;
    assert!(again.unlisted.is_empty(), "{again:?}");
    assert!(mob.is_member("worker").await);
}

/// One identity's refusal never fails the pass. A worker (a member that is
/// no identity entry) holding a listed name refuses that identity alone,
/// typed (`NameHeldByWorker`); so do an identity the roster declares twice
/// (`DuplicateDeclaration`) and a first-boot request for an identity the
/// roster does not declare (`UndeclaredFirstBootRequest`). The other listed
/// identity is seated, the worker keeps its seat, its session and its
/// generation, and the seal unlists none of them: an entry declared twice
/// is left as it was, and stays listed.
///
/// RED: let the actor fail the chunk when MobMachine takes no arm for one
/// declaration (return the error from `declare_identity_entries`), with the
/// `RefusedNameHeldByWorker` arm dropped: the pass fails, and the other
/// identity is not seated. With the arm dropped alone, the worker's name is
/// answered `Failed`, not the typed refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_holding_one_listed_name_refuses_that_identity_alone() {
    let mob = ApplyMob::new("apply-worker-name").await;
    mob.handle
        .spawn_spec(worker_spec("worker"))
        .await
        .expect("spawn a worker");
    let session = mob.session("worker").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared("twice")]))
        .await;
    let (twice_session, _) = seated_on(&seated, "twice").expect("the entry is seated");

    let outcome = mob
        .apply(
            DeclaredRoster::complete([
                declared("worker"),
                declared("declared"),
                declared("twice"),
                declared("twice"),
            ])
            .with_first_boot_request("undeclared", FirstBootRequest::Fresh),
        )
        .await;
    for (name, refusal) in [
        ("worker", DeclaredEntryRefusal::NameHeldByWorker),
        ("twice", DeclaredEntryRefusal::DuplicateDeclaration),
        (
            "undeclared",
            DeclaredEntryRefusal::UndeclaredFirstBootRequest,
        ),
    ] {
        assert!(
            matches!(
                answer(&outcome, name),
                DeclaredEntryOutcome::Refused { refusal: answered } if *answered == refusal
            ),
            "{name}: {outcome:?}"
        );
    }
    assert!(
        matches!(seated_on(&outcome, "declared"), Some((_, None))),
        "the pass goes on: {outcome:?}"
    );
    assert!(
        outcome.unlisted.is_empty(),
        "an entry declared twice stays listed: {outcome:?}"
    );
    assert_eq!(mob.standing("worker"), None, "the worker is no entry");
    assert_eq!(mob.session("worker").await, session);
    assert_eq!(mob.generation("worker").await, Some(Generation::new(0)));
    assert!(
        matches!(mob.standing("twice"), Some(EntryStanding::Seated(_))),
        "an entry declared twice is left as it was"
    );
    assert_eq!(mob.session("twice").await, twice_session);
    assert_eq!(mob.generation("twice").await, Some(Generation::new(0)));
    assert!(!mob.is_member("undeclared").await);
}

/// An undeclared role move holds the member, so nothing builds it under its
/// previous role: an apply that declares a seated entry under another role,
/// with no migration declared from its current role, answers
/// `RoleMigrationHeld` and records the host preparation
/// `RoleMigrationUndeclared`. The idle member is released, and every wake is
/// refused `HostPreparationPending`, a peer delivery's and a host's alike.
/// Only an apply ends the hold: one that declares the migration restamps
/// the member under the new role on its own session, and it wakes.
///
/// RED: decide `Kept` while the declared role differs (drop the role
/// comparison from the verdict helper, as a reload that changes the host's
/// spec alone does): the apply answers `Kept`, no hold is recorded, and the
/// peer delivery wakes the member under its previous role.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undeclared_reprofile_refuses_a_peer_wake_with_host_preparation_pending() {
    let mob = ApplyMob::new("apply-role-hold").await;
    let seated = mob.apply(DeclaredRoster::partial([declared("held")])).await;
    let (session, _) = seated_on(&seated, "held").expect("the identity is seated");
    mob.wake("held").await;

    let moved = DeclaredRoster::partial([declared_as(
        "held",
        "lead",
        crate::MobRuntimeMode::TurnDriven,
    )]);
    let held = mob.apply(moved.clone()).await;
    assert!(
        matches!(
            answer(&held, "held"),
            DeclaredEntryOutcome::RoleMigrationHeld { from, to }
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{held:?}"
    );
    assert_eq!(
        mob.host_preparation("held"),
        Some(HostPreparationCause::RoleMigrationUndeclared)
    );
    // The idle member is released.
    mob.reaches("held", dsl::MemberMaterializationPhase::Dormant)
        .await;

    let peer_wake = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| crate::runtime::state::MobCommand::WakeMember {
            agent_identity: id("held"),
            cause: dsl::MemberWakeCause::PeerDelivery,
            observed_missing: false,
            input_class: dsl::PeerInputClass::Content,
            sender_waking: false,
            reply_tx,
        })
        .await
        .expect("the peer wake reaches the actor");
    let peer_answer = tokio::time::timeout(STEP, peer_wake)
        .await
        .expect("the peer wake answers")
        .expect("the actor replies");
    assert!(
        matches!(
            peer_answer,
            Err(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::HostPreparationPending
            ))
        ),
        "{peer_answer:?}"
    );
    let host_wake = tokio::time::timeout(STEP, mob.handle.ensure_member_live(&id("held")))
        .await
        .expect("the wake answers");
    assert!(
        matches!(
            host_wake,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::HostPreparationPending,
                ..
            })
        ),
        "{host_wake:?}"
    );
    assert_eq!(
        mob.materialization("held"),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "a refused wake builds nothing"
    );
    let still = mob.apply(moved).await;
    assert!(
        matches!(
            answer(&still, "held"),
            DeclaredEntryOutcome::RoleMigrationHeld { .. }
        ),
        "the same move is held again: {still:?}"
    );

    let migrated = mob
        .apply_settled(
            DeclaredRoster::partial([declared_as(
                "held",
                "lead",
                crate::MobRuntimeMode::TurnDriven,
            )])
            .with_role_migration("held", "worker"),
            "held",
        )
        .await;
    assert!(
        matches!(
            answer(&migrated, "held"),
            DeclaredEntryOutcome::RoleMigrated { generation } if *generation == Generation::new(1)
        ),
        "{migrated:?}"
    );
    assert_eq!(
        mob.host_preparation("held"),
        None,
        "the apply ends the hold"
    );
    assert_eq!(
        mob.session("held").await,
        session,
        "the migration keeps the member's session"
    );
    let member = mob
        .handle
        .get_member(&id("held"))
        .await
        .expect("roster read")
        .expect("the member is seated");
    assert_eq!(
        (member.role.as_str(), member.generation),
        ("lead", Generation::new(1))
    );
    mob.wake("held").await;
}

/// A runtime-mode change under the same role is a lifecycle fact: the apply
/// restamps the member with the declared mode on its own session, at its
/// next generation (`Restamped`), and MobMachine records the mode. Once the
/// restamp settled, the same declaration keeps the seat.
///
/// RED: drop the runtime-mode comparison from the verdict helper (decide
/// `Kept` when the role matches): the apply answers `Kept`, and the member
/// stays TurnDriven at generation 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_profile_runtime_mode_change_rebuilds_with_the_new_mode() {
    let mob = ApplyMob::new("apply-mode-restamp").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared("restamped")]))
        .await;
    let (session, _) = seated_on(&seated, "restamped").expect("the identity is seated");
    mob.wake("restamped").await;

    let autonomous = || {
        DeclaredRoster::partial([declared_as(
            "restamped",
            "worker",
            crate::MobRuntimeMode::AutonomousHost,
        )])
    };
    let restamped = mob.apply_settled(autonomous(), "restamped").await;
    assert!(
        matches!(
            answer(&restamped, "restamped"),
            DeclaredEntryOutcome::Restamped { generation } if *generation == Generation::new(1)
        ),
        "{restamped:?}"
    );
    let member = mob
        .handle
        .get_member(&id("restamped"))
        .await
        .expect("roster read")
        .expect("the member is seated");
    assert_eq!(
        (member.generation, member.runtime_mode),
        (Generation::new(1), crate::MobRuntimeMode::AutonomousHost)
    );
    assert_eq!(
        mob.session("restamped").await,
        session,
        "the restamp keeps the member's session"
    );
    assert!(matches!(
        mob.standing("restamped"),
        Some(EntryStanding::Seated(facts))
            if facts.runtime_mode == crate::MobRuntimeMode::AutonomousHost
    ));

    let again = mob.apply_settled(autonomous(), "restamped").await;
    assert!(
        matches!(answer(&again, "restamped"), DeclaredEntryOutcome::Kept),
        "the same declaration keeps the seat: {again:?}"
    );
    assert_eq!(mob.generation("restamped").await, Some(Generation::new(1)));
}

/// Held creation follows the host's hold policy, declared on every apply,
/// so it needs no state directory: an identity whose creation the host
/// holds and that was never created awaits its held creation
/// (`AwaitingHeldCreation`), the apply never seats it, and a dormant seat of
/// it is refused, typed. A restart forgets the cause until the next apply
/// declares it again, and that apply answers the same. The host's creation
/// (a spawn holding the entry's custody, the step the held protocol's
/// activation commits) creates the member, and the next apply keeps it.
///
/// RED: drop `held_creation` from the verdict helper (decide `SeatOwed`):
/// the first apply seats the identity Dormant, outside the held path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_creation_identity_is_never_seated_outside_the_held_path_even_without_a_state_dir() {
    let mut mob = ApplyMob::new("apply-held").await;
    let held = || DeclaredRoster::complete([declared("held").with_held_creation(true)]);
    let first = mob.apply(held()).await;
    assert!(
        matches!(
            answer(&first, "held"),
            DeclaredEntryOutcome::AwaitingHeldCreation
        ),
        "{first:?}"
    );
    assert_eq!(
        mob.standing("held"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::HeldCreation))
    );
    assert!(!mob.is_member("held").await);
    let refused = mob
        .handle
        .seat_dormant_members(vec![worker_spec("held").with_entry_custody(true)])
        .await
        .expect("the seat batch answers");
    assert!(
        matches!(
            &refused[0],
            DormantSeatOutcome::Refused {
                error: MobError::WiringError(_),
                ..
            }
        ),
        "a dormant seat never creates a held identity: {refused:?}"
    );
    assert!(!mob.is_member("held").await);

    mob.restart().await;
    assert_eq!(
        mob.standing("held"),
        None,
        "a restart forgets the cause until the next apply declares it"
    );
    let after_restart = mob.apply(held()).await;
    assert!(
        matches!(
            answer(&after_restart, "held"),
            DeclaredEntryOutcome::AwaitingHeldCreation
        ),
        "{after_restart:?}"
    );
    assert!(!mob.is_member("held").await);
    assert!(
        !mob.journal().await.iter().any(|event| matches!(
            &event.kind,
            MobEventKind::MemberSpawned(spawned) if spawned.agent_identity.as_str() == "held"
        )),
        "nothing seated the identity"
    );

    mob.handle
        .spawn_spec(worker_spec("held").with_entry_custody(true))
        .await
        .expect("the host creates the held identity");
    assert!(matches!(
        mob.standing("held"),
        Some(EntryStanding::Seated(_))
    ));
    let created = mob.apply_settled(held(), "held").await;
    assert!(
        matches!(answer(&created, "held"), DeclaredEntryOutcome::Kept),
        "{created:?}"
    );
}

/// Held creation follows the host's current hold policy, and nothing is
/// kept of an earlier one: an identity declared held awaits its held
/// creation, and the next apply, under a policy that no longer holds it,
/// seats it Dormant. Once created, an identity declared held again keeps
/// its seat: a hold covers only an identity never created.
///
/// RED: keep an earlier apply's hold (let the verdict helper answer
/// `AwaitHeldCreation` for an entry unseated `HeldCreation`, whatever the
/// declaration): the second apply answers `AwaitingHeldCreation` again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_creation_follows_the_hosts_current_hold_policy() {
    let mob = ApplyMob::new("apply-hold-policy").await;
    let first = mob
        .apply(DeclaredRoster::partial([
            declared("policy").with_held_creation(true)
        ]))
        .await;
    assert!(
        matches!(
            answer(&first, "policy"),
            DeclaredEntryOutcome::AwaitingHeldCreation
        ),
        "{first:?}"
    );
    let released = mob
        .apply(DeclaredRoster::partial([declared("policy")]))
        .await;
    assert!(
        matches!(seated_on(&released, "policy"), Some((_, None))),
        "{released:?}"
    );
    assert!(matches!(
        mob.standing("policy"),
        Some(EntryStanding::Seated(_))
    ));
    let held_again = mob
        .apply(DeclaredRoster::partial([
            declared("policy").with_held_creation(true)
        ]))
        .await;
    assert!(
        matches!(answer(&held_again, "policy"), DeclaredEntryOutcome::Kept),
        "{held_again:?}"
    );
}

/// A placed identity is hosted on its first use: the apply records the
/// entry unseated (`HostedOnFirstUse`) and seats nothing, and a dormant
/// seat of it is refused, typed: its host creates the member (a placed
/// spawn holding the entry's custody, which MobMachine admits for this
/// cause alone). Nothing is written.
///
/// RED: drop the placement from the verdict helper (decide a placed
/// identity `SeatOwed`): the apply seats it Dormant in this process, and its
/// host's first use finds a local member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_placed_identity_is_hosted_on_its_first_use_and_never_seated_dormant() {
    let mob = ApplyMob::new("apply-placed").await;
    let journal = mob.journal().await.len();
    let mut spec = worker_spec("placed");
    spec.placement = Some(dsl::HostId("apply-placed-host".to_string()));
    let outcome = mob
        .apply(DeclaredRoster::partial([DeclaredEntry::new(spec)]))
        .await;
    assert!(
        matches!(
            answer(&outcome, "placed"),
            DeclaredEntryOutcome::HostedOnFirstUse
        ),
        "{outcome:?}"
    );
    assert_eq!(
        mob.standing("placed"),
        Some(EntryStanding::Unseated(
            UnseatedEntryCause::HostedOnFirstUse
        ))
    );
    let refused = mob
        .handle
        .seat_dormant_members(vec![worker_spec("placed").with_entry_custody(true)])
        .await
        .expect("the seat batch answers");
    assert!(
        matches!(
            &refused[0],
            DormantSeatOutcome::Refused {
                error: MobError::WiringError(_),
                ..
            }
        ),
        "a dormant seat never creates a placed identity: {refused:?}"
    );
    assert!(!mob.is_member("placed").await);
    assert_eq!(mob.journal().await.len(), journal, "nothing is written");
}

/// A candidate composition (non-authoritative, over the mob's store)
/// declares nothing: every identity of its apply is answered `Refused` with
/// `NonAuthoritative`, typed, carrying the verdict an authoritative
/// composition would give it (the listed member is kept, the new identity is
/// owed its seat); its seal unlists nothing, and the journal, the roster and
/// the entries are as they were.
///
/// RED: drop the composition authority from the verdict helper (decide a
/// candidate's declarations as an authoritative composition's): the listed
/// identity is answered `Kept`, and the new one is decided `SeatOwed`, which
/// the candidate's dormant seat refuses untyped. (The seal keeps its own
/// composition guard, so it unlists nothing either way.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn candidate_apply_writes_nothing_and_answers_every_identity_typed() {
    let mut mob = ApplyMob::new("apply-candidate").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("listed"),
            declared("left-out"),
        ]))
        .await;
    for name in ["listed", "left-out"] {
        assert!(seated_on(&seated, name).is_some(), "{name}: {seated:?}");
    }
    mob.restart_as(MobCompositionAuthority::NonAuthoritative)
        .await;
    let journal = mob.journal().await.len();

    let outcome = mob
        .apply(DeclaredRoster::complete([
            declared("listed"),
            declared("new"),
        ]))
        .await;
    for (name, would_be) in [
        ("listed", DeclaredEntryVerdict::Kept),
        ("new", DeclaredEntryVerdict::SeatOwed),
    ] {
        assert!(
            matches!(
                answer(&outcome, name),
                DeclaredEntryOutcome::Refused {
                    refusal: DeclaredEntryRefusal::NonAuthoritative { would_be: answered }
                } if *answered == would_be
            ),
            "{name}: {outcome:?}"
        );
    }
    assert!(
        outcome.unlisted.is_empty(),
        "a candidate unlists nothing: {outcome:?}"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a candidate writes no row"
    );
    assert!(mob.is_member("listed").await);
    assert!(mob.is_member("left-out").await);
    assert_eq!(mob.standing("new"), None);
    assert!(matches!(
        mob.standing("left-out"),
        Some(EntryStanding::Seated(_))
    ));
}

/// A candidate composition over a store a host filled before identity
/// entries existed reports, for each listed member, the verdict the
/// authoritative apply gives it once its adoption decided the member: the
/// declaration carries the observation the adoption decided on, so MobMachine
/// decides on the basis that adoption gives. A legacy member with both marks
/// is kept (`would_be` `Kept`), one the roster moves to another role with no
/// migration declared is held (`RoleMigrationHeld`), and a raw member with
/// no mark keeps the name a worker's (`NameHeldByWorker`). The candidate
/// adopts nothing and writes nothing.
///
/// RED (`RED-B-shell-drops-observation.patch`): the declaration carries no
/// observation: both legacy members report `NameHeldByWorker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_reports_a_listed_legacy_members_verdict_after_its_adoption() {
    let mut mob = ApplyMob::new("apply-candidate-legacy").await;
    for spec in [
        durably_marked(identity_labelled("legacy", "legacy")),
        durably_marked(identity_labelled("moved", "moved")),
        worker_spec("raw"),
    ] {
        mob.handle
            .spawn_spec(spec)
            .await
            .expect("a host's member, seated before identity entries existed");
    }
    mob.restart_as(MobCompositionAuthority::NonAuthoritative)
        .await;
    let journal = mob.journal().await.len();

    let outcome = mob
        .apply(DeclaredRoster::partial([
            declared("legacy"),
            declared_as("moved", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("raw"),
        ]))
        .await;
    for (name, would_be) in [
        ("legacy", DeclaredEntryVerdict::Kept),
        ("moved", DeclaredEntryVerdict::RoleMigrationHeld),
        ("raw", DeclaredEntryVerdict::NameHeldByWorker),
    ] {
        assert!(
            matches!(
                answer(&outcome, name),
                DeclaredEntryOutcome::Refused {
                    refusal: DeclaredEntryRefusal::NonAuthoritative { would_be: answered }
                } if *answered == would_be
            ),
            "{name}: {outcome:?}"
        );
    }
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a candidate writes no row"
    );
    for name in ["legacy", "moved", "raw"] {
        assert!(mob.is_member(name).await, "{name} keeps its member");
        assert_eq!(
            mob.standing(name),
            None,
            "{name}: a candidate adopts nothing"
        );
    }
}

/// Apply a complete roster of `members` declared identities, restart, and
/// apply the same roster again: the second apply answers every identity
/// `Kept`, in chunks of `chunk` identities (the mob's override of
/// [`DECLARED_APPLY_CHUNK`], when given), appends no journal row, creates
/// and reads no session and wakes no member. Returns the time the restart
/// and the second apply took together.
async fn unchanged_roster_appends_no_row_and_wakes_none(
    members: usize,
    chunk: Option<usize>,
) -> Duration {
    let mut mob = ApplyMob::new("apply-unchanged").await;
    if let Some(chunk) = chunk {
        crate::runtime::declared_apply::set_declared_apply_chunk_for_test(
            mob.handle.mob_id(),
            chunk,
        );
    }
    let chunk = chunk.unwrap_or(DECLARED_APPLY_CHUNK);
    let names: Vec<String> = (0..members)
        .map(|index| format!("declared-{index:05}"))
        .collect();
    let roster = || DeclaredRoster::complete(names.iter().map(|name| declared(name.as_str())));
    let first = mob.apply(roster()).await;
    assert_eq!(first.entries.len(), members);
    assert!(
        first.entries.values().all(|outcome| matches!(
            outcome,
            DeclaredEntryOutcome::Seated {
                history_unavailable: None,
                ..
            }
        )),
        "every identity is seated"
    );

    let started = std::time::Instant::now();
    mob.restart().await;
    let journal = mob.journal().await.len();
    let reads = (
        mob.service.session_read_calls(),
        mob.service.persisted_session_load_call_count(),
    );
    let second = mob.apply(roster()).await;
    let elapsed = started.elapsed();
    assert_eq!(second.entries.len(), members);
    assert!(
        second
            .entries
            .values()
            .all(|outcome| matches!(outcome, DeclaredEntryOutcome::Kept)),
        "every identity keeps its seat"
    );
    assert!(second.unlisted.is_empty());
    let per_apply: Vec<usize> = (0..members)
        .step_by(chunk)
        .map(|start| chunk.min(members - start))
        .collect();
    assert_eq!(
        crate::runtime::declared_apply::declared_apply_decisions_for_test(mob.handle.mob_id()),
        [per_apply.clone(), per_apply].concat(),
        "each apply decides the roster in chunks of {chunk}, one machine step each"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "an unchanged roster appends no row"
    );
    assert_eq!(
        (
            mob.service.session_read_calls(),
            mob.service.persisted_session_load_call_count(),
        ),
        reads,
        "an unchanged roster reads no session"
    );
    assert!(
        mob.service.recorded_create_requests().await.is_empty(),
        "no session was created"
    );
    assert_eq!(
        mob.service.active_session_count().await,
        0,
        "no member was woken"
    );
    let dormant = mob
        .handle
        .machine_state_watch_rx
        .borrow()
        .member_materialization
        .values()
        .filter(|phase| matches!(phase, dsl::MemberMaterializationPhase::Dormant))
        .count();
    assert_eq!(dormant, members, "every member stays Dormant");
    elapsed
}

/// The chunk of the lane's unchanged-roster row, in place of
/// [`DECLARED_APPLY_CHUNK`].
const UNCHANGED_ROSTER_TEST_CHUNK: usize = 8;

/// An unchanged roster of two chunks and one identity more writes nothing:
/// see [`unchanged_roster_appends_no_row_and_wakes_none`]. The row's chunks
/// are [`UNCHANGED_ROSTER_TEST_CHUNK`] identities (the mob's chunk
/// override): a debug build checks every MobMachine invariant after each
/// machine step and each replayed row, some of them quadratic in the seated
/// members, so two chunks of [`DECLARED_APPLY_CHUNK`] take many minutes
/// there. The real chunk at scale is
/// [`unchanged_roster_of_10000_dormant_identities_appends_no_row_and_wakes_none`].
///
/// Guard: MobMachine decides each declaration in memory, so an
/// unchanged roster writes no row and wakes no member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unchanged_roster_of_two_chunks_appends_no_row_and_wakes_none() {
    unchanged_roster_appends_no_row_and_wakes_none(
        2 * UNCHANGED_ROSTER_TEST_CHUNK + 1,
        Some(UNCHANGED_ROSTER_TEST_CHUNK),
    )
    .await;
}

/// [`unchanged_roster_of_two_chunks_appends_no_row_and_wakes_none`] at
/// 10,000 identities and the real chunk, inside the 60 s restart bound: the
/// restart and the apply of the unchanged roster together. The counters are
/// the assertion; the wall clock is a smoke bound. Run explicitly, in the
/// release profile, as the other scale rows are.
///
/// Guard: the gate of the in-memory decision at the roster sizes hosts run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "scale row: run explicitly in the release profile"]
async fn unchanged_roster_of_10000_dormant_identities_appends_no_row_and_wakes_none() {
    let elapsed = unchanged_roster_appends_no_row_and_wakes_none(10_000, None).await;
    assert!(
        elapsed < Duration::from_mins(1),
        "the restart and the unchanged apply took {elapsed:?}"
    );
}

/// A first-boot `Resume` request seats its identity Dormant on the
/// request's session (the identity's committed session from before the
/// upgrade) and wakes nothing: no session is created, loaded or built. The
/// seat carries the request out: the identity's first-boot preparation,
/// owed from the start, ends, and the answer names the request carried out.
/// The next apply, without the request (the host consumed it), keeps the
/// seat and carries nothing out.
///
/// RED: let the dormant seat keep the first-boot preparation (drop its
/// removal from `CommitDormantSeatRunning`): the seated entry still owes
/// `FirstBootRow`, and every wake of it is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_boot_resume_request_seats_on_its_session_and_never_wakes() {
    let mob = ApplyMob::host_pending("apply-first-boot", &["imported"]).await;
    assert_eq!(
        mob.preparation_owed("imported"),
        Some(dsl::HostPreparationCause::FirstBootRow),
        "the host owes the identity's first-boot preparation"
    );
    let committed = SessionId::new();
    mob.service
        .replace_persisted_session(Session::with_id(committed.clone()))
        .await;
    let outcome = mob
        .apply(
            DeclaredRoster::complete([declared("imported")]).with_first_boot_request(
                "imported",
                FirstBootRequest::Resume {
                    session_id: committed.clone(),
                },
            ),
        )
        .await;
    assert_eq!(
        seated_on(&outcome, "imported"),
        Some((committed.clone(), None)),
        "{outcome:?}"
    );
    assert_eq!(
        outcome.first_boot_requests_carried_out,
        BTreeSet::from([id("imported")]),
        "the seat carries the request out"
    );
    assert_eq!(mob.session("imported").await, committed);
    assert_eq!(
        mob.materialization("imported"),
        Some(dsl::MemberMaterializationPhase::Dormant)
    );
    assert!(
        mob.service.recorded_create_requests().await.is_empty(),
        "no session was created"
    );
    assert_eq!(
        mob.service
            .durable_reads_of(&committed)
            .load_persisted_session,
        0,
        "the session was not loaded"
    );
    assert_eq!(
        mob.host_preparation("imported"),
        None,
        "the seat ends the first-boot preparation"
    );
    assert_eq!(mob.preparation_owed("imported"), None);

    let kept = mob
        .apply(DeclaredRoster::complete([declared("imported")]))
        .await;
    assert!(
        matches!(answer(&kept, "imported"), DeclaredEntryOutcome::Kept),
        "{kept:?}"
    );
    assert!(kept.first_boot_requests_carried_out.is_empty(), "{kept:?}");
    assert_eq!(
        mob.materialization("imported"),
        Some(dsl::MemberMaterializationPhase::Dormant)
    );
}

/// A first-boot `Fresh` request starts its identity's fresh life on a new
/// session, answered `FreshLife`: an unseated identity lets its archived
/// session record go and is seated fresh, and a seated member is rotated
/// onto a fresh session. Until then the first-boot preparation the host owes
/// both refuses the seated member's wakes; the fresh life carries the
/// request out and ends it.
///
/// RED: let the rotation's commit keep the first-boot preparation (drop the
/// `FirstBootRow` removal from the `CommitMemberRotation` arms): the rotated
/// member still owes `FirstBootRow` after the apply that carried its request
/// out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_first_boot_request_starts_a_fresh_life() {
    let mut mob = ApplyMob::new("apply-fresh-life").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("reset-unseated"),
            declared("reset-seated"),
        ]))
        .await;
    let (unseated_session, _) = seated_on(&seated, "reset-unseated").expect("seated");
    let (seated_session, _) = seated_on(&seated, "reset-seated").expect("seated");
    mob.wake("reset-unseated").await;
    mob.apply(DeclaredRoster::complete([declared("reset-seated")]))
        .await;
    assert_eq!(
        mob.archived_record("reset-unseated"),
        Some(dsl::SessionId::from_domain(&unseated_session))
    );
    mob.restart_host_pending(&["reset-unseated", "reset-seated"])
        .await;
    for name in ["reset-unseated", "reset-seated"] {
        assert_eq!(
            mob.preparation_owed(name),
            Some(dsl::HostPreparationCause::FirstBootRow),
            "{name}"
        );
    }
    mob.wake_refused_for_host_preparation("reset-seated").await;

    let reset = mob
        .apply(
            DeclaredRoster::complete([declared("reset-unseated"), declared("reset-seated")])
                .with_first_boot_request("reset-unseated", FirstBootRequest::Fresh)
                .with_first_boot_request("reset-seated", FirstBootRequest::Fresh),
        )
        .await;
    for (name, previous) in [
        ("reset-unseated", &unseated_session),
        ("reset-seated", &seated_session),
    ] {
        let fresh = match answer(&reset, name) {
            DeclaredEntryOutcome::FreshLife { session_id } => session_id.clone(),
            other => panic!("{name} starts a fresh life: {other:?}"),
        };
        assert_ne!(&fresh, previous, "{name}");
        assert_eq!(mob.session(name).await, fresh, "{name}");
        assert_eq!(
            mob.preparation_owed(name),
            None,
            "{name}: the fresh life ends the first-boot preparation"
        );
    }
    assert_eq!(
        reset.first_boot_requests_carried_out,
        BTreeSet::from([id("reset-unseated"), id("reset-seated")]),
        "{reset:?}"
    );
    assert_eq!(
        mob.archived_record("reset-unseated"),
        None,
        "the record is let go"
    );
}

/// A seated member's first-boot `Resume` request, carried with a role move
/// the roster does not declare, is carried out in the declaration's own
/// step: the member is answered `RoleMigrationHeld`, the answer names the
/// request carried out, and the role hold takes the place of the first-boot
/// preparation in that step, so no wake finds the member owing neither.
/// Before the apply its first-boot preparation refuses its wakes; after it,
/// its role hold does.
///
/// RED: declare the identity without its request's kind (pass
/// `FirstBootRequestKind::None` with every declaration): the step keeps the
/// first-boot preparation, which masks the role hold, and the entry owes
/// `FirstBootRow` after an apply whose request the host consumes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seated_members_first_boot_resume_with_a_role_move_holds_it_in_one_step() {
    let mut mob = ApplyMob::new("apply-first-boot-held").await;
    let seated = mob.apply(DeclaredRoster::partial([declared("held")])).await;
    let (session, _) = seated_on(&seated, "held").expect("the identity is seated");
    mob.restart_host_pending(&["held"]).await;
    assert_eq!(
        mob.host_preparation("held"),
        Some(HostPreparationCause::FirstBootRow)
    );
    mob.wake_refused_for_host_preparation("held").await;

    let moved = mob
        .apply(
            DeclaredRoster::partial([declared_as(
                "held",
                "lead",
                crate::MobRuntimeMode::TurnDriven,
            )])
            .with_first_boot_request(
                "held",
                FirstBootRequest::Resume {
                    session_id: session.clone(),
                },
            ),
        )
        .await;
    assert!(
        matches!(
            answer(&moved, "held"),
            DeclaredEntryOutcome::RoleMigrationHeld { from, to }
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{moved:?}"
    );
    assert_eq!(
        moved.first_boot_requests_carried_out,
        BTreeSet::from([id("held")]),
        "the seated member carries the request out"
    );
    assert_eq!(
        mob.host_preparation("held"),
        Some(HostPreparationCause::RoleMigrationUndeclared),
        "the role hold takes the first-boot preparation's place"
    );
    mob.wake_refused_for_host_preparation("held").await;
    assert_eq!(mob.session("held").await, session);
}

/// An unlisted identity listed again comes back as the same identity on its
/// own archived session: the end of its unlisted retirement records the
/// session it archived (live, and again on the replay after a restart), and
/// the apply that lists it again seats it Dormant on that session, at its
/// next generation, with no wake, no new session and no fresh life. Its
/// history stays in the session's durable body, which its first wake
/// revives.
///
/// RED: drop the record from the retirement's end (or seat every SeatOwed
/// identity fresh in `owed_seat`): the identity is seated on its fresh
/// generation-1 session, and its history stays behind on the archived one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlisted_identity_listed_again_revives_on_its_archived_session() {
    let mut mob = ApplyMob::new("apply-revive").await;
    let seated = mob
        .apply(DeclaredRoster::complete([declared("revived")]))
        .await;
    let (session, _) = seated_on(&seated, "revived").expect("the identity is seated");
    mob.wake("revived").await;

    let unlisted = mob.apply(empty_roster()).await;
    assert!(
        matches!(
            unlisted.unlisted.get(&id("revived")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );
    assert_eq!(
        mob.standing("revived"),
        None,
        "the unlisted identity is no entry"
    );
    assert!(mob.service.test_is_session_archived(&session).await);
    assert_eq!(
        mob.archived_record("revived"),
        Some(dsl::SessionId::from_domain(&session))
    );

    mob.restart().await;
    assert_eq!(
        mob.standing("revived"),
        None,
        "the replay of the retirement's end ends the entry again"
    );
    assert_eq!(
        mob.archived_record("revived"),
        Some(dsl::SessionId::from_domain(&session)),
        "and records the session again"
    );

    let listed = mob
        .apply(DeclaredRoster::complete([declared("revived")]))
        .await;
    assert_eq!(
        seated_on(&listed, "revived"),
        Some((session.clone(), None)),
        "{listed:?}"
    );
    assert_eq!(mob.session("revived").await, session);
    assert_eq!(mob.generation("revived").await, Some(Generation::new(1)));
    assert_eq!(
        mob.materialization("revived"),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "no wake"
    );
    assert_eq!(
        mob.archived_record("revived"),
        None,
        "the seat drops the record"
    );
    assert!(
        mob.service.recorded_create_requests().await.is_empty(),
        "no session was created"
    );
    assert!(
        mob.service
            .persisted_session_clone(&session)
            .await
            .is_some(),
        "its history is where it was"
    );
    assert!(matches!(
        mob.standing("revived"),
        Some(EntryStanding::Seated(facts)) if facts.session_id.as_ref() == Some(&session)
    ));
}

/// An unlisted retirement a crash interrupted after its start row is
/// finished by the restart as it would have finished live: the replay marks
/// the entry again from the start row's cause (`Unlisted`), the start
/// re-drives the retirement, and its end ends the entry and records the
/// session it archived (the member never woke: the session its seat named,
/// which no build created).
///
/// RED: let the replay of a pending retirement's start row leave its mark
/// out (drop its `recover_unlisted_retirement_mark`): the re-driven
/// retirement ends as a plain one, which keeps the entry, unseated and owed
/// its seat. Report the unborn session's release as the runtime walk
/// classifies it (drop the unborn branch for `RuntimeReleasedOnlyHostOwned`
/// in `retirement_prepare_archive`): the entry ends with no archived session
/// recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_unlisted_retirement_ends_its_entry_after_a_restart() {
    let mut mob = ApplyMob::new("apply-unlisted-restart").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("listed"),
            declared("unlisted"),
        ]))
        .await;
    let (session, _) = seated_on(&seated, "unlisted").expect("the identity is seated");
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unlisted"),
        "retire-runtime-quiesce",
    );
    let sealing = {
        let handle = mob.handle.clone();
        tokio::spawn(async move {
            handle
                .apply_declared_roster(DeclaredRoster::complete([declared("listed")]))
                .await
        })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the unlisted retirement starts");
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("unlisted"), Some(MemberRetirementCause::Unlisted))],
        "the start row records the cause"
    );

    mob.restart().await;
    hold.release();
    let _ = tokio::time::timeout(STEP, sealing).await;

    // The restart re-drives the retirement in the background: wait for its
    // end, not only for the member to leave the listing, which a retiring
    // member does at once.
    mob.retirement_ended("unlisted").await;
    assert_eq!(
        mob.standing("unlisted"),
        None,
        "the re-driven retirement's end ends the entry"
    );
    assert_eq!(
        mob.archived_record("unlisted"),
        Some(dsl::SessionId::from_domain(&session)),
        "and records the session it archived"
    );
    assert!(matches!(
        mob.standing("listed"),
        Some(EntryStanding::Seated(_))
    ));
}

/// One declared apply of a mob runs at a time: an apply called while
/// another one runs is refused, typed and retryable
/// (`LifecycleOperationPending`), and declares and writes nothing. Once the
/// running apply ends, the next one runs.
///
/// RED: let `OpenDeclaredApply` open an apply while one is open (drop the
/// `OpenDeclaredApplyBusy` arm and `OpenDeclaredApplyOpened`'s
/// `no_apply_open` guard): the second apply runs inside the first one's
/// pass and seats its identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_apply_while_another_runs_is_refused_retryable() {
    let mob = ApplyMob::new("apply-serialized").await;
    mob.apply(DeclaredRoster::complete([
        declared("listed"),
        declared("unlisted"),
    ]))
    .await;
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unlisted"),
        "retire-runtime-quiesce",
    );
    let sealing = {
        let handle = mob.handle.clone();
        tokio::spawn(async move {
            handle
                .apply_declared_roster(DeclaredRoster::complete([declared("listed")]))
                .await
        })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the running apply's seal retires the unlisted entry's member");
    let journal = mob.journal().await.len();

    let refused = tokio::time::timeout(
        STEP,
        mob.handle
            .apply_declared_roster(DeclaredRoster::partial([declared("other")])),
    )
    .await
    .expect("the second apply answers");
    assert!(
        matches!(refused, Err(MobError::LifecycleOperationPending { .. })),
        "{refused:?}"
    );
    assert_eq!(
        mob.standing("other"),
        None,
        "the refused apply declares nothing"
    );
    assert_eq!(mob.journal().await.len(), journal, "and writes nothing");

    hold.release();
    let sealed = tokio::time::timeout(STEP, sealing)
        .await
        .expect("the running apply answers")
        .expect("the running apply's task")
        .expect("the running apply runs");
    assert!(
        matches!(
            sealed.unlisted.get(&id("unlisted")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{sealed:?}"
    );
    let next = mob
        .apply(DeclaredRoster::partial([declared("other")]))
        .await;
    assert!(
        matches!(seated_on(&next, "other"), Some((_, None))),
        "the next apply runs: {next:?}"
    );
}

/// An unlisted identity whose archived session is gone from the store (its
/// retention purged it) is seated on a fresh session when it is listed
/// again, never left unseatable: the apply's answer and the seat's journal
/// row carry the typed notice `HistoryUnavailable`, naming the lost
/// session, and the record is let go. An identity whose member never woke
/// had no history to lose: it is seated again with no notice.
///
/// RED: answer the lost session's refusal (`SessionUnavailableForResume`,
/// `Absent`) as the identity's failure (drop the fallback in
/// `realize_seats`): the identity is answered `Failed`, stays unseated, and
/// every later apply fails it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_identity_whose_archived_session_is_gone_is_seated_fresh_with_a_notice() {
    let mob = ApplyMob::new("apply-history-lost").await;
    let roster = || DeclaredRoster::complete([declared("purged"), declared("never-woken")]);
    let seated = mob.apply(roster()).await;
    let (purged, _) = seated_on(&seated, "purged").expect("the identity is seated");
    mob.wake("purged").await;
    let unlisted = mob.apply(empty_roster()).await;
    assert_eq!(unlisted.unlisted.len(), 2, "{unlisted:?}");
    assert_eq!(
        mob.archived_record("purged"),
        Some(dsl::SessionId::from_domain(&purged))
    );
    // The store's retention purges the archived session.
    mob.service.delete_persisted_session(&purged).await;

    let listed = mob.apply(roster()).await;
    let fresh = fresh_seat_session_id(
        mob.handle.mob_id(),
        mob.handle.incarnation(),
        &id("purged"),
        Generation::new(1),
    );
    assert_eq!(
        seated_on(&listed, "purged"),
        Some((fresh.clone(), Some(HistoryUnavailable::new(purged.clone())))),
        "{listed:?}"
    );
    assert_eq!(mob.session("purged").await, fresh);
    assert_eq!(mob.archived_record("purged"), None, "the record is let go");
    let seats: Vec<(Generation, Option<HistoryUnavailable>)> = mob
        .lifecycle()
        .await
        .into_iter()
        .filter_map(|event| match event {
            MemberLifecycleEvent::Spawned {
                agent_identity,
                generation,
                history_unavailable,
                ..
            } if agent_identity == id("purged") => Some((generation, history_unavailable)),
            _ => None,
        })
        .collect();
    assert_eq!(
        seats,
        vec![
            (Generation::new(0), None),
            (Generation::new(1), Some(HistoryUnavailable::new(purged))),
        ],
        "the seat's row carries the notice"
    );
    assert!(
        matches!(seated_on(&listed, "never-woken"), Some((_, None))),
        "{listed:?}"
    );
}

/// Q1 (a) for an identity that owes a kickoff: an autonomous identity whose
/// archived session is gone from the store is embodied on a fresh session
/// (its kickoff runs once there), and the notice rides both its answer and
/// its spawn's journal row.
///
/// RED: let the spawn path drop the spec's notice and the apply answer
/// `Embodied` without one (the embodied seat before this fix): neither the
/// answer nor the row carries it, and the host is never told that the
/// identity's history was lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_autonomous_identity_whose_archived_session_is_gone_is_embodied_fresh_with_a_notice() {
    let mob = ApplyMob::new("apply-history-lost-autonomous").await;
    let roster = || {
        DeclaredRoster::complete([declared_as(
            "autonomous",
            "worker",
            crate::MobRuntimeMode::AutonomousHost,
        )])
    };
    let embodied = mob.apply(roster()).await;
    let purged = match answer(&embodied, "autonomous") {
        DeclaredEntryOutcome::Embodied {
            session_id,
            history_unavailable: None,
        } => session_id.clone(),
        other => panic!("the autonomous identity is embodied: {other:?}"),
    };
    let unlisted = mob.apply(empty_roster()).await;
    assert!(
        matches!(
            unlisted.unlisted.get(&id("autonomous")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );
    assert_eq!(
        mob.archived_record("autonomous"),
        Some(dsl::SessionId::from_domain(&purged))
    );
    // The store's retention purges the archived session.
    mob.service.delete_persisted_session(&purged).await;

    let listed = mob.apply(roster()).await;
    let fresh = fresh_seat_session_id(
        mob.handle.mob_id(),
        mob.handle.incarnation(),
        &id("autonomous"),
        Generation::new(1),
    );
    assert!(
        matches!(
            answer(&listed, "autonomous"),
            DeclaredEntryOutcome::Embodied {
                session_id,
                history_unavailable: Some(notice),
            } if session_id == &fresh && notice == &HistoryUnavailable::new(purged.clone())
        ),
        "the identity is embodied fresh with the notice: {listed:?}"
    );
    assert_eq!(
        mob.archived_record("autonomous"),
        None,
        "the record is let go"
    );
    let seats: Vec<(Generation, Option<HistoryUnavailable>)> = mob
        .lifecycle()
        .await
        .into_iter()
        .filter_map(|event| match event {
            MemberLifecycleEvent::Spawned {
                agent_identity,
                generation,
                history_unavailable,
                ..
            } if agent_identity == id("autonomous") => Some((generation, history_unavailable)),
            _ => None,
        })
        .collect();
    assert_eq!(
        seats,
        vec![
            (Generation::new(0), None),
            (Generation::new(1), Some(HistoryUnavailable::new(purged))),
        ],
        "the spawn's row carries the notice"
    );
}

/// An unlisted identity listed again while a host store refuses its archived
/// session for a poisoned scope is deferred, typed and retryable, as it is
/// when the store cannot read the session now: the store serves a poisoned
/// scope again at a later call. It is never seated on a fresh session, its
/// record is kept, and the next apply, with the scope served again, seats
/// it on its archived session with its history. A scope the store has
/// quarantined stays refused until the realm is reopened: that identity's
/// entry fails, as every store refusal failed it before, and it is not
/// seated on a fresh session either. The pass goes on for the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archived_session_behind_a_poisoned_scope_defers_its_identity_and_a_quarantined_one_fails_it()
 {
    use meerkat_core::service::SessionError;
    use meerkat_runtime::store::spi::SpiError;

    fn store_scope_poisoned() -> SessionError {
        SessionError::Store(Box::new(
            SpiError::ScopePoisoned {
                scope: "rt:refused".to_string(),
                cause: "the host refused a batch of this scope".to_string(),
            }
            .into_read(),
        ))
    }
    fn store_scope_quarantined() -> SessionError {
        SessionError::Store(Box::new(
            SpiError::ScopeQuarantined {
                scope: "rt:refused".to_string(),
                cause: "conflicted in the store at version 2".to_string(),
            }
            .into_read(),
        ))
    }
    /// The entry's answer, by its kind and the kind of its error.
    fn kind(outcome: &DeclaredEntryOutcome) -> &'static str {
        match outcome {
            DeclaredEntryOutcome::Deferred {
                reason: MobError::SessionError(SessionError::Store(_)),
            } => "deferred for the store's refusal",
            DeclaredEntryOutcome::Failed {
                error: MobError::SessionError(SessionError::Store(_)),
            } => "failed for the store's refusal",
            DeclaredEntryOutcome::Kept => "kept",
            _ => "another answer",
        }
    }

    let mob = ApplyMob::new("apply-history-refused").await;
    let roster = || {
        DeclaredRoster::complete([
            declared("poisoned"),
            declared("quarantined"),
            declared("bystander"),
        ])
    };
    let seated = mob.apply(roster()).await;
    let (poisoned, _) = seated_on(&seated, "poisoned").expect("the identity is seated");
    let (quarantined, _) = seated_on(&seated, "quarantined").expect("the identity is seated");
    mob.wake("poisoned").await;
    mob.wake("quarantined").await;
    let unlisted = mob
        .apply(DeclaredRoster::complete([declared("bystander")]))
        .await;
    assert!(
        matches!(
            unlisted.unlisted.get(&id("poisoned")),
            Some(UnlistedEntryOutcome::Retired)
        ) && matches!(
            unlisted.unlisted.get(&id("quarantined")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );

    mob.service
        .refuse_resume_authority_observes(&poisoned, store_scope_poisoned);
    mob.service
        .refuse_resume_authority_observes(&quarantined, store_scope_quarantined);
    let refused = mob.apply(roster()).await;
    // Gathered before any is judged, so that one print shows all three.
    let seen = [
        (
            "poisoned",
            kind(answer(&refused, "poisoned")),
            mob.is_member("poisoned").await,
        ),
        (
            "quarantined",
            kind(answer(&refused, "quarantined")),
            mob.is_member("quarantined").await,
        ),
        (
            "bystander",
            kind(answer(&refused, "bystander")),
            mob.is_member("bystander").await,
        ),
    ];
    assert_eq!(
        seen,
        [
            ("poisoned", "deferred for the store's refusal", false),
            ("quarantined", "failed for the store's refusal", false),
            ("bystander", "kept", true),
        ],
        "(the identity, its entry's answer, whether it is seated): {refused:?}"
    );
    assert_eq!(
        mob.standing("poisoned"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)),
        "the deferred identity's seat stays owed"
    );
    assert_eq!(
        mob.archived_record("poisoned"),
        Some(dsl::SessionId::from_domain(&poisoned)),
        "the deferred identity's record is kept"
    );

    // The store serves the poisoned scope again: the next apply seats the
    // identity on its archived session.
    mob.service.answer_resume_authority_observes(&poisoned);
    let revived = mob.apply(roster()).await;
    assert_eq!(
        seated_on(&revived, "poisoned"),
        Some((poisoned.clone(), None)),
        "{revived:?}"
    );
}

/// An unlisted identity listed again while the store cannot read its
/// archived session now is deferred, typed and retryable, for that identity
/// alone: it is never seated on a fresh session (an unreadable session is
/// not an absent one), its record is kept, and the next apply, with the
/// store readable, seats it on its archived session with its history.
///
/// RED: let the fallback in `realize_seats` take every refused revival seat
/// (any refusal read as the session's loss): the identity is seated on a
/// fresh session with `HistoryUnavailable` while its history is intact.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_archived_session_defers_its_identity_and_never_seats_it_fresh() {
    let mob = ApplyMob::new("apply-history-unreadable").await;
    let roster = || DeclaredRoster::complete([declared("revived"), declared("bystander")]);
    let seated = mob.apply(roster()).await;
    let (session, _) = seated_on(&seated, "revived").expect("the identity is seated");
    mob.wake("revived").await;
    let unlisted = mob
        .apply(DeclaredRoster::complete([declared("bystander")]))
        .await;
    assert!(
        matches!(
            unlisted.unlisted.get(&id("revived")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );

    mob.service
        .fail_next_resume_authority_observes_for(&session, 1);
    let deferred = mob.apply(roster()).await;
    assert!(
        matches!(
            answer(&deferred, "revived"),
            DeclaredEntryOutcome::Deferred {
                reason: MobError::SessionError(meerkat_core::service::SessionError::Store(_))
            }
        ),
        "{deferred:?}"
    );
    assert!(
        matches!(answer(&deferred, "bystander"), DeclaredEntryOutcome::Kept),
        "the pass goes on: {deferred:?}"
    );
    assert!(
        !mob.is_member("revived").await,
        "never seated on a fresh session"
    );
    assert_eq!(
        mob.standing("revived"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed))
    );
    assert_eq!(
        mob.archived_record("revived"),
        Some(dsl::SessionId::from_domain(&session)),
        "the record is kept"
    );

    let revived = mob.apply(roster()).await;
    assert_eq!(
        seated_on(&revived, "revived"),
        Some((session.clone(), None)),
        "{revived:?}"
    );
    assert!(
        mob.service
            .persisted_session_clone(&session)
            .await
            .is_some(),
        "its history is where it was"
    );
}

/// Retiring a declared identity that stays listed does not remove it: the
/// host's retire ends the member, and the entry outlives the retirement,
/// unseated and owed its seat, with its archived session recorded. The next
/// apply of the roster seats it again on that session. A host removes an
/// identity by unlisting it.
///
/// RED: end the entry at the end of every retirement (as identity entries
/// did before the declared apply): the entry is gone after the retire, and
/// the next apply seats the identity on a fresh session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_identity_that_stays_listed_is_seated_again_on_its_session() {
    let mob = ApplyMob::new("apply-retire-listed").await;
    let roster = || DeclaredRoster::complete([declared("retired")]);
    let seated = mob.apply(roster()).await;
    let (session, _) = seated_on(&seated, "retired").expect("the identity is seated");
    mob.wake("retired").await;
    tokio::time::timeout(STEP, mob.handle.retire(id("retired")))
        .await
        .expect("the retire answers")
        .expect("the host retires the member");
    assert!(!mob.is_member("retired").await);
    assert_eq!(
        mob.standing("retired"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)),
        "the entry outlives the retirement"
    );
    assert_eq!(
        mob.archived_record("retired"),
        Some(dsl::SessionId::from_domain(&session))
    );
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("retired"), None)],
        "the host's retirement records no cause"
    );

    let reseated = mob.apply(roster()).await;
    assert_eq!(
        seated_on(&reseated, "retired"),
        Some((session, None)),
        "{reseated:?}"
    );
    assert_eq!(mob.generation("retired").await, Some(Generation::new(1)));
}

/// A retirement that only released a host-owned session archives nothing,
/// live or replayed: the identity's next seat is the same after a restart
/// as without one, a fresh session, never the other host's live session.
/// The live end records an archived session only for an Archived disposal,
/// and the terminal row's replay-only `session_archived` lets the replay
/// apply the same condition.
///
/// RED: let the replay record the session whatever the disposal (the replay
/// before this fix, which the row did not tell): after the restart the
/// identity holds an archived record of the host's session, and the apply
/// seats it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_owned_retirement_records_no_archived_session_live_or_replayed() {
    let mut mob = ApplyMob::new("apply-host-owned-retirement").await;
    let roster = || DeclaredRoster::complete([declared("hosted-session")]);
    let seated = mob.apply(roster()).await;
    let (session, _) = seated_on(&seated, "hosted-session").expect("the identity is seated");
    mob.wake("hosted-session").await;
    // The member's durable session belongs to another host: its retirement
    // releases the runtime only.
    mob.service.set_archive_authority_unknown(&session).await;
    mob.service.set_archive_not_found(&session).await;
    tokio::time::timeout(STEP, mob.handle.retire(id("hosted-session")))
        .await
        .expect("the retire answers")
        .expect("the retire succeeds");
    assert_eq!(
        mob.standing("hosted-session"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)),
        "the listed entry outlives the retirement"
    );
    assert_eq!(
        mob.archived_record("hosted-session"),
        None,
        "a host-owned session is not archived here"
    );

    mob.restart().await;
    assert_eq!(
        mob.standing("hosted-session"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)),
        "the replay restores the entry unseated"
    );
    assert_eq!(
        mob.archived_record("hosted-session"),
        None,
        "the replay records no archived session either"
    );
    let listed = mob.apply(roster()).await;
    let fresh = fresh_seat_session_id(
        mob.handle.mob_id(),
        mob.handle.incarnation(),
        &id("hosted-session"),
        Generation::new(1),
    );
    assert_eq!(
        seated_on(&listed, "hosted-session"),
        Some((fresh, None)),
        "seated as without the restart, on a fresh session: {listed:?}"
    );
}

/// Where `name`'s identity entry stands on `handle`, when it is one.
fn entry_standing(handle: &MobHandle, name: &str) -> Option<EntryStanding> {
    match handle
        .identity_entry(&id(name))
        .expect("the entry read answers")
    {
        IdentityEntryRead::Entry(view) => Some(view.standing),
        IdentityEntryRead::NotAnEntry { .. }
        | IdentityEntryRead::Unreadable { .. }
        | IdentityEntryRead::Removed => None,
    }
}

/// An externally bound identity entry's retirement replays as its live end
/// did. Declared hosted on its first use, created by its host's spawn with
/// entry custody (bound to its external peer, with no session of its own),
/// retired, then restarted, it stays hosted on its first use, never owed a
/// local seat: the replay reads the incarnation's spawn row (a peer-only
/// member reference) as hosted elsewhere.
///
/// RED: let the replay read a hosted incarnation from a placed spawn id
/// alone (no peer-only member reference): after the restart the entry reads
/// `SeatOwed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_declared_external_identity_is_hosted_on_its_first_use_across_restarts() {
    let _serial = lock_real_comms_tests();
    let definition = with_unique_mob_id(
        sample_definition_with_external_backend(),
        "apply-external-entry",
    );
    let mob_id = definition.id.clone();
    let storage = MobStorage::in_memory();
    let (handle, _service) =
        create_test_mob_with_real_comms_and_storage(definition, storage.clone()).await;
    let external =
        spawn_live_external_peer(&test_comms_name_for(&mob_id, "worker", "external-entry")).await;
    let mut spec = SpawnMemberSpec::host_root("worker", id("external-entry"));
    spec.binding = Some(external.binding());
    let declared_outcome = tokio::time::timeout(
        STEP,
        handle.apply_declared_roster(DeclaredRoster::complete([DeclaredEntry::new(spec.clone())])),
    )
    .await
    .expect("the apply answers")
    .expect("the apply runs");
    assert!(
        matches!(
            declared_outcome.entries.get(&id("external-entry")),
            Some(DeclaredEntryOutcome::HostedOnFirstUse)
        ),
        "{declared_outcome:?}"
    );

    // The host creates the member: its spawn holds the entry's custody.
    let owner_context = handle
        .create_generated_ops_owner_context_for_test()
        .await
        .expect("an owner context");
    handle
        .spawn_spec_receipt_with_owner_context(spec.with_entry_custody(true), owner_context)
        .await
        .expect("the host's spawn creates the external member");
    assert!(
        matches!(
            entry_standing(&handle, "external-entry"),
            Some(EntryStanding::Seated(_))
        ),
        "the external member is the entry's"
    );

    tokio::time::timeout(STEP, handle.retire(id("external-entry")))
        .await
        .expect("the retire answers")
        .expect("the retire succeeds");
    assert_eq!(
        entry_standing(&handle, "external-entry"),
        Some(EntryStanding::Unseated(
            UnseatedEntryCause::HostedOnFirstUse
        )),
        "the live end keeps the entry hosted on its first use"
    );

    crash_stop_and_release_routes(handle).await;
    let (handle, _service) = resume_test_mob_with_real_comms(storage).await;
    assert_eq!(
        entry_standing(&handle, "external-entry"),
        Some(EntryStanding::Unseated(
            UnseatedEntryCause::HostedOnFirstUse
        )),
        "the replay keeps the entry hosted on its first use"
    );
    drop(external);
}

/// A descriptive facet change is no lifecycle fact: an apply that changes
/// only the declared display name, labels, context or instructions of a
/// seated identity answers `Kept` and writes nothing. The member keeps its
/// session, its generation and its live materialization: no rotation, no
/// restamp and no new life. The host keeps the facets it declares, and its
/// next build of the member applies them.
///
/// Guard: `DeclareIdentityEntry` takes no facet, so no verdict reads one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_descriptive_facet_change_is_never_a_new_life() {
    let mob = ApplyMob::new("apply-facets").await;
    let faceted = |display_name: &str, instruction: &str| {
        let mut spec = worker_spec("faceted");
        spec.labels = Some(BTreeMap::from([(
            "display_name".to_string(),
            display_name.to_string(),
        )]));
        spec.context = Some(serde_json::json!({ "title": display_name }));
        spec.additional_instructions = Some(vec![instruction.to_string()]);
        DeclaredRoster::complete([DeclaredEntry::new(spec)])
    };
    let seated = mob.apply(faceted("Analyst", "Answer briefly.")).await;
    let (session, _) = seated_on(&seated, "faceted").expect("the identity is seated");
    mob.wake("faceted").await;
    let journal = mob.journal().await.len();
    let creates = mob.service.recorded_create_requests().await.len();

    let renamed = mob
        .apply(faceted("Senior analyst", "Answer in detail."))
        .await;
    assert!(
        matches!(answer(&renamed, "faceted"), DeclaredEntryOutcome::Kept),
        "{renamed:?}"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a facet change writes no row"
    );
    assert_eq!(
        mob.service.recorded_create_requests().await.len(),
        creates,
        "and creates no session"
    );
    assert_eq!(mob.session("faceted").await, session);
    assert_eq!(mob.generation("faceted").await, Some(Generation::new(0)));
    assert_eq!(
        mob.materialization("faceted"),
        Some(dsl::MemberMaterializationPhase::Live),
        "the live member keeps serving"
    );
}

/// The labels of `pairs`.
fn label_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// A complete roster of `name`, a turn-driven worker whose build carries the
/// labels `built` and whose declaration names the labels `declared`.
fn roster_built_and_declared(
    name: &str,
    built: &[(&str, &str)],
    declared: &[(&str, &str)],
) -> DeclaredRoster {
    let mut spec = worker_spec(name);
    spec.labels = Some(label_map(built));
    DeclaredRoster::complete([DeclaredEntry::new(spec).with_declared_labels(label_map(declared))])
}

/// A complete roster of `name`, declared from its lifecycle facts only, whose
/// declaration names the labels `declared`.
fn roster_declaring_labels(name: &str, declared: &[(&str, &str)]) -> DeclaredRoster {
    DeclaredRoster::complete([declared_facts_only(name).with_declared_labels(label_map(declared))])
}

/// The labels of `name`'s last seat row in `journal`.
fn seat_row_labels(journal: &[MobEvent], name: &str) -> Option<BTreeMap<String, String>> {
    journal.iter().rev().find_map(|event| match &event.kind {
        MobEventKind::MemberSpawned(spawned) if spawned.agent_identity.as_str() == name => {
            Some(spawned.labels.clone())
        }
        _ => None,
    })
}

impl ApplyMob {
    /// `name`'s labels as the mob's roster holds them.
    async fn labels(&self, name: &str) -> BTreeMap<String, String> {
        self.handle
            .get_member(&id(name))
            .await
            .expect("roster read")
            .unwrap_or_else(|| panic!("{name} is a member"))
            .labels
    }
}

/// A roster-owned identity the apply keeps follows the labels its host's
/// declaration names, on its roster entry and nowhere else. A host seats an
/// identity whose build carries the labels it declares and one more that
/// only its build step adds, restarts, and declares the identity again from
/// its lifecycle facts only, with other values and a key the member never
/// carried. The apply answers `Kept`, and the roster entry reads the declared
/// values and the new key beside the label the build step added. Nothing else
/// moves: the journal holds no new row, no session is created or read, and
/// the member stays Dormant on its session at its generation. The journal's
/// seat row is not rewritten either: after a further restart the roster reads
/// the labels the member was seated with, and that start's declaration is
/// followed again.
///
/// RED: let the declaration step follow nothing (return from
/// `MobActor::follow_declared_labels` at once): the entry keeps the labels of
/// its seat after the first restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_identity_follows_the_labels_its_declaration_names() {
    let mut mob = ApplyMob::new("apply-labels-follow").await;
    let built = [
        ("built", "yes"),
        ("group", "Research"),
        ("team", "Research"),
    ];
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &built,
            &[("group", "Research"), ("team", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    assert_eq!(mob.labels("scout").await, label_map(&built));

    mob.restart().await;
    let journal = mob.journal().await.len();
    let reads = (
        mob.service.session_read_calls(),
        mob.service.persisted_session_load_call_count(),
    );
    let moved = [("desk", "north"), ("group", "Field"), ("team", "Field")];
    let followed = [
        ("built", "yes"),
        ("desk", "north"),
        ("group", "Field"),
        ("team", "Field"),
    ];
    let outcome = mob.apply(roster_declaring_labels("scout", &moved)).await;
    assert!(
        matches!(answer(&outcome, "scout"), DeclaredEntryOutcome::Kept),
        "{outcome:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&followed),
        "the entry takes the declared keys and keeps the one its build added"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a followed label writes no row"
    );
    assert_eq!(
        (
            mob.service.session_read_calls(),
            mob.service.persisted_session_load_call_count(),
        ),
        reads,
        "and reads no session"
    );
    assert!(
        mob.service.recorded_create_requests().await.is_empty(),
        "no session was created"
    );
    assert_eq!(
        mob.service.active_session_count().await,
        0,
        "no member was woken"
    );
    assert_eq!(mob.session("scout").await, session);
    assert_eq!(mob.generation("scout").await, Some(Generation::new(0)));
    assert_eq!(
        mob.materialization("scout"),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member stays Dormant"
    );

    mob.restart().await;
    assert_eq!(
        mob.labels("scout").await,
        label_map(&built),
        "the journal keeps the labels the member was seated with"
    );
    let again = mob.apply(roster_declaring_labels("scout", &moved)).await;
    assert!(
        matches!(answer(&again, "scout"), DeclaredEntryOutcome::Kept),
        "{again:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&followed),
        "each start's declaration is followed"
    );
    assert_eq!(mob.session("scout").await, session);
    assert_eq!(mob.generation("scout").await, Some(Generation::new(0)));
}

/// A live member follows its declaration without being touched: the roster
/// entry takes the declared labels while the member keeps serving on its
/// session at its generation, and no row is written and no session created.
/// What the member's own session was built with stays its until its next
/// build.
///
/// RED: seat a successor for the labels (realize the kept identity's label
/// change as a respawn with labels): the generation moves and a seat row is
/// written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_member_follows_its_declaration_and_keeps_serving() {
    let mob = ApplyMob::new("apply-labels-live").await;
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &[("group", "Research")],
            &[("group", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    mob.wake("scout").await;
    let journal = mob.journal().await.len();
    let creates = mob.service.recorded_create_requests().await.len();

    let outcome = mob
        .apply(roster_declaring_labels("scout", &[("group", "Field")]))
        .await;
    assert!(
        matches!(answer(&outcome, "scout"), DeclaredEntryOutcome::Kept),
        "{outcome:?}"
    );
    assert_eq!(mob.labels("scout").await, label_map(&[("group", "Field")]));
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a followed label writes no row"
    );
    assert_eq!(
        mob.service.recorded_create_requests().await.len(),
        creates,
        "and creates no session"
    );
    assert_eq!(mob.session("scout").await, session);
    assert_eq!(mob.generation("scout").await, Some(Generation::new(0)));
    assert_eq!(
        mob.materialization("scout"),
        Some(dsl::MemberMaterializationPhase::Live),
        "the live member keeps serving"
    );
}

/// A declaration that names no labels follows none, whatever build it
/// carries: the labels of a kept identity's composed build are its host's to
/// apply at the member's next build, and are not the declaration's.
///
/// RED: follow the labels of the declaration's spec in place of the labels
/// it names (read `spec.labels` where `declared_labels` is read): the entry
/// takes the build's labels.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declaration_that_names_no_labels_follows_none() {
    let mob = ApplyMob::new("apply-labels-unnamed").await;
    let built = |group: &str| {
        let mut spec = worker_spec("scout");
        spec.labels = Some(label_map(&[("group", group)]));
        DeclaredRoster::complete([DeclaredEntry::new(spec)])
    };
    let seated = mob.apply(built("Research")).await;
    assert!(seated_on(&seated, "scout").is_some(), "{seated:?}");

    let outcome = mob.apply(built("Field")).await;
    assert!(
        matches!(answer(&outcome, "scout"), DeclaredEntryOutcome::Kept),
        "{outcome:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&[("group", "Research")]),
        "the entry keeps the labels of its seat"
    );
}

/// A candidate composition follows no declared label: its apply declares
/// nothing, so the listed identity is refused `NonAuthoritative` (it would be
/// kept) and its roster entry keeps the labels it had.
///
/// RED: follow the labels of an identity whose refusal reports `Kept` as the
/// verdict an authoritative composition would give: the candidate's roster
/// entry takes the declared labels.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_composition_follows_no_declared_label() {
    let mut mob = ApplyMob::new("apply-labels-candidate").await;
    let built = [("group", "Research")];
    let seated = mob
        .apply(roster_built_and_declared("scout", &built, &built))
        .await;
    assert!(seated_on(&seated, "scout").is_some(), "{seated:?}");
    mob.restart_as(MobCompositionAuthority::NonAuthoritative)
        .await;

    let outcome = mob
        .apply(roster_declaring_labels("scout", &[("group", "Field")]))
        .await;
    assert!(
        matches!(
            answer(&outcome, "scout"),
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NonAuthoritative {
                    would_be: DeclaredEntryVerdict::Kept
                }
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&built),
        "a candidate follows no label"
    );
}

/// A member the apply seats is seated with the labels its declaration names.
/// The host's build gives one declared key another value, lacks another, and
/// adds a key of its own: the seat reads both declared keys as declared and
/// keeps the build's own key. The seat row carries them, so a restart reads
/// the same labels from the journal, and the same declaration, from its
/// lifecycle facts only, keeps the seat and writes nothing.
///
/// RED: seat the build's labels as they are (return from
/// `DeclaredEntry::seat_declared_labels` at once): the seat reads the build's
/// value for the declared key and lacks the other, in the roster and in its
/// seat row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seat_is_made_with_the_labels_its_declaration_names() {
    let mut mob = ApplyMob::new("apply-labels-seat").await;
    let declared = [("group", "Research"), ("team", "Research")];
    let seated_with = [
        ("built", "yes"),
        ("group", "Research"),
        ("team", "Research"),
    ];
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &[("built", "yes"), ("group", "Customized")],
            &declared,
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    assert_eq!(
        mob.labels("scout").await,
        label_map(&seated_with),
        "the seat reads the declared keys as declared and keeps the build's own"
    );
    assert_eq!(
        seat_row_labels(&mob.journal().await, "scout"),
        Some(label_map(&seated_with)),
        "the seat row carries them"
    );

    mob.restart().await;
    assert_eq!(
        mob.labels("scout").await,
        label_map(&seated_with),
        "a restart reads the seat row"
    );
    let journal = mob.journal().await.len();
    let kept = mob.apply(roster_declaring_labels("scout", &declared)).await;
    assert!(
        matches!(answer(&kept, "scout"), DeclaredEntryOutcome::Kept),
        "{kept:?}"
    );
    assert_eq!(mob.labels("scout").await, label_map(&seated_with));
    assert_eq!(mob.journal().await.len(), journal, "nothing is written");
    assert_eq!(mob.session("scout").await, session);
    assert_eq!(mob.generation("scout").await, Some(Generation::new(0)));
}

/// The one statement of the seat rule
/// (`SpawnMemberSpec::seat_declared_labels`): the labels a declaration
/// names are set over a spec's own. A key the spec holds under another
/// value takes the declared one, a key it lacks is added, every other key
/// stays, and naming none leaves a spec as it is, also one that carries no
/// labels.
///
/// RED: keep the spec's own value of a key it already holds (insert only
/// where the key is vacant): the spec reads the build's group.
#[test]
fn a_spec_seats_the_labels_a_declaration_names_over_its_own() {
    let mut spec = spec_as("scout", "worker", crate::MobRuntimeMode::TurnDriven);
    spec.labels = Some(label_map(&[("built", "yes"), ("group", "Customized")]));
    spec.seat_declared_labels(&label_map(&[("group", "Research"), ("team", "Research")]));
    assert_eq!(
        spec.labels,
        Some(label_map(&[
            ("built", "yes"),
            ("group", "Research"),
            ("team", "Research"),
        ]))
    );

    let mut bare = spec_as("scout", "worker", crate::MobRuntimeMode::TurnDriven);
    bare.labels = None;
    bare.seat_declared_labels(&label_map(&[]));
    assert_eq!(
        bare.labels, None,
        "naming none leaves a spec without labels as it is"
    );
    bare.seat_declared_labels(&label_map(&[("group", "Research")]));
    assert_eq!(bare.labels, Some(label_map(&[("group", "Research")])));
}

/// A declaration that moves a member's runtime mode and names other labels
/// is carried out in one apply: the member is restamped on its own session
/// at its next generation, and its roster entry reads the declared labels
/// right after that apply, beside the label only its seat carried. The
/// restamp's seat row carries them. The labels of the build the declaration
/// carries are not read: a restamp builds nothing from the spec.
///
/// RED: follow the labels of kept identities alone (leave
/// `RuntimeModeRestamp` out of `MobActor::follow_declared_labels`): the
/// restamped member reads the group it was seated with, in the roster and
/// in its new seat row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restamp_carries_the_labels_its_declaration_names() {
    let mob = ApplyMob::new("apply-labels-restamp").await;
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &[("built", "yes"), ("group", "Research")],
            &[("group", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    mob.wake("scout").await;

    let moved = || {
        let mut spec = spec_as("scout", "worker", crate::MobRuntimeMode::AutonomousHost);
        spec.labels = Some(label_map(&[("built", "later"), ("group", "Customized")]));
        DeclaredRoster::complete([DeclaredEntry::new(spec)
            .with_declared_labels(label_map(&[("desk", "north"), ("group", "Field")]))])
    };
    let restamped = mob.apply_settled(moved(), "scout").await;
    assert!(
        matches!(
            answer(&restamped, "scout"),
            DeclaredEntryOutcome::Restamped { generation } if *generation == Generation::new(1)
        ),
        "{restamped:?}"
    );
    let carried = [("built", "yes"), ("desk", "north"), ("group", "Field")];
    assert_eq!(
        mob.labels("scout").await,
        label_map(&carried),
        "the restamped member reads the declared labels beside its seat's own"
    );
    assert_eq!(
        seat_row_labels(&mob.journal().await, "scout"),
        Some(label_map(&carried)),
        "the restamp's seat row carries them"
    );
    assert_eq!(
        mob.session("scout").await,
        session,
        "the restamp keeps the member's session"
    );
    assert_eq!(mob.generation("scout").await, Some(Generation::new(1)));
}

/// A declaration that moves a member's role with its declared migration and
/// names other labels is carried out in one apply, as a move of the runtime
/// mode is: the member is migrated on its own session at its next
/// generation, and its roster entry and the migration's seat row read the
/// declared labels beside the label only its seat carried. The labels of
/// the build the declaration carries are not read.
///
/// RED: follow the labels of kept and restamped identities alone (leave
/// `RoleMigrate` out of `MobActor::follow_declared_labels`): the migrated
/// member reads the group it was seated with, in the roster and in its new
/// seat row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_migration_carries_the_labels_its_declaration_names() {
    let mob = ApplyMob::new("apply-labels-migration").await;
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &[("built", "yes"), ("group", "Research")],
            &[("group", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    mob.wake("scout").await;

    let moved = || {
        let mut spec = spec_as("scout", "lead", crate::MobRuntimeMode::TurnDriven);
        spec.labels = Some(label_map(&[("built", "later"), ("group", "Customized")]));
        DeclaredRoster::complete([DeclaredEntry::new(spec)
            .with_declared_labels(label_map(&[("desk", "north"), ("group", "Field")]))])
        .with_role_migration("scout", "worker")
    };
    let migrated = mob.apply_settled(moved(), "scout").await;
    assert!(
        matches!(
            answer(&migrated, "scout"),
            DeclaredEntryOutcome::RoleMigrated { generation } if *generation == Generation::new(1)
        ),
        "{migrated:?}"
    );
    let carried = [("built", "yes"), ("desk", "north"), ("group", "Field")];
    assert_eq!(
        mob.labels("scout").await,
        label_map(&carried),
        "the migrated member reads the declared labels beside its seat's own"
    );
    assert_eq!(
        seat_row_labels(&mob.journal().await, "scout"),
        Some(label_map(&carried)),
        "the migration's seat row carries them"
    );
    assert_eq!(
        mob.session("scout").await,
        session,
        "the migration keeps the member's session"
    );
}

/// A member held for a role move reads the labels its declaration names.
/// `scout`'s declaration moves its role with no declared migration and
/// names another group: the apply holds the move, at this apply and at the
/// next, and nothing of the member moves. Its roster entry reads the
/// declared group all the same, on the same session and generation: a
/// label is no part of the role move that is held.
///
/// RED: leave a held role move out of the followed verdicts
/// (`RoleMigrationHeld` in `MobActor::follow_declared_labels`): the held
/// member reads the group it was seated with for as long as the hold lasts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_held_for_a_role_move_reads_the_labels_its_declaration_names() {
    let mob = ApplyMob::new("apply-labels-held-move").await;
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &[("group", "Research")],
            &[("group", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");
    let moved = || {
        DeclaredRoster::complete([
            declared_as("scout", "lead", crate::MobRuntimeMode::TurnDriven)
                .with_build(DeclaredBuild::FactsOnly)
                .with_declared_labels(label_map(&[("group", "Field")])),
        ])
    };
    for attempt in ["the first apply", "the next apply"] {
        let held = mob.apply(moved()).await;
        assert!(
            matches!(
                answer(&held, "scout"),
                DeclaredEntryOutcome::RoleMigrationHeld { .. }
            ),
            "{attempt}: {held:?}"
        );
        assert_eq!(
            mob.labels("scout").await,
            label_map(&[("group", "Field")]),
            "{attempt}: the held member reads the declared group"
        );
        assert_eq!(
            mob.session("scout").await,
            session,
            "{attempt}: the same session"
        );
        assert_eq!(
            mob.generation("scout").await,
            Some(Generation::new(0)),
            "{attempt}: the same generation"
        );
    }
}

/// A member whose rotation waits reads the labels its declaration names.
/// On a service that keeps its members' sessions in memory only, a
/// declaration that moves a member's runtime mode rotates it, and a member
/// that holds work defers the rotation. `scout` holds work (its kickoff's
/// turn runs on) when its declaration moves its runtime mode and names
/// another group: the apply answers deferred, the member stays on its
/// session, and its roster entry reads the declared group meanwhile.
///
/// RED: leave a rotation out of the followed verdicts (`RoleRotate` in
/// `MobActor::follow_declared_labels`): the entry reads the group the
/// member was seated with while the rotation waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_that_waits_leaves_the_declared_labels_read() {
    let mob = ApplyMob::new("apply-labels-rotation-waits").await;
    let mut working = spec_as("scout", "worker", crate::MobRuntimeMode::AutonomousHost)
        .with_initial_message(meerkat_core::types::ContentInput::from("Keep working."));
    working.labels = Some(label_map(&[("group", "Research")]));
    let embodied = mob
        .apply(DeclaredRoster::complete([
            DeclaredEntry::new(working).with_declared_labels(label_map(&[("group", "Research")]))
        ]))
        .await;
    let session = match answer(&embodied, "scout") {
        DeclaredEntryOutcome::Embodied { session_id, .. } => session_id.clone(),
        other => panic!("the identity is embodied: {other:?}"),
    };
    // The kickoff's turn runs on: the member holds work.
    let deadline = tokio::time::Instant::now() + STEP;
    while !mob
        .service
        .recorded_start_turn_prompts()
        .await
        .iter()
        .any(|(ran_on, ran)| ran_on == &session && ran == "Keep working.")
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "scout's kickoff never ran"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    mob.service.keep_member_sessions_in_memory();

    let mut moved = spec_as("scout", "worker", crate::MobRuntimeMode::TurnDriven);
    moved.labels = Some(label_map(&[("group", "Field")]));
    let waiting = mob
        .apply(DeclaredRoster::complete([
            DeclaredEntry::new(moved).with_declared_labels(label_map(&[("group", "Field")]))
        ]))
        .await;
    assert!(
        matches!(
            answer(&waiting, "scout"),
            DeclaredEntryOutcome::Deferred { .. }
        ),
        "a member that holds work defers its rotation: {waiting:?}"
    );
    assert_eq!(mob.session("scout").await, session, "the same session");
    assert_eq!(
        mob.labels("scout").await,
        label_map(&[("group", "Field")]),
        "the entry reads the declared group while the rotation waits"
    );
}

/// A changed label takes effect at the apply even where the runtime mode
/// change of the same declaration waits for the member's work. `scout`
/// holds work (its kickoff's turn runs on) when its declaration moves its
/// runtime mode and names another group: the member step is the runtime
/// mode restamp, which a member that holds work defers. The roster entry
/// reads the declared group right after the answer, on the same generation
/// and session and under the runtime mode the member had, and no row is
/// written.
///
/// RED: let the labels wait with the restamp (follow the labels of kept
/// identities alone in `MobActor::follow_declared_labels`): the entry reads
/// the group the member was seated with while the restamp waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restamp_that_waits_for_its_members_work_leaves_the_declared_labels_read() {
    let mob = ApplyMob::new("apply-labels-restamp-waits").await;
    let mut working = spec_as("scout", "worker", crate::MobRuntimeMode::AutonomousHost)
        .with_initial_message(meerkat_core::types::ContentInput::from("Keep working."));
    working.labels = Some(label_map(&[("group", "Research")]));
    let embodied = mob
        .apply(DeclaredRoster::complete([
            DeclaredEntry::new(working).with_declared_labels(label_map(&[("group", "Research")]))
        ]))
        .await;
    let session = match answer(&embodied, "scout") {
        DeclaredEntryOutcome::Embodied { session_id, .. } => session_id.clone(),
        other => panic!("the identity is embodied: {other:?}"),
    };
    // The kickoff's turn runs on: the member holds work.
    let deadline = tokio::time::Instant::now() + STEP;
    while !mob
        .service
        .recorded_start_turn_prompts()
        .await
        .iter()
        .any(|(ran_on, ran)| ran_on == &session && ran == "Keep working.")
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "scout's kickoff never ran"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let journal = mob.journal().await.len();

    let waiting = mob
        .apply(DeclaredRoster::complete([declared_as(
            "scout",
            "worker",
            crate::MobRuntimeMode::TurnDriven,
        )
        .with_build(DeclaredBuild::FactsOnly)
        .with_declared_labels(label_map(&[("group", "Field")]))]))
        .await;
    assert!(
        matches!(
            answer(&waiting, "scout"),
            DeclaredEntryOutcome::Deferred { .. }
        ),
        "a member that holds work defers its restamp: {waiting:?}"
    );
    let member = mob
        .handle
        .get_member(&id("scout"))
        .await
        .expect("roster read")
        .expect("the member is seated");
    assert_eq!(
        member.labels,
        label_map(&[("group", "Field")]),
        "the entry reads the declared group while the restamp waits"
    );
    assert_eq!(
        (member.generation, member.runtime_mode),
        (Generation::new(0), crate::MobRuntimeMode::AutonomousHost),
        "no restamp"
    );
    assert_eq!(mob.session("scout").await, session, "the same session");
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a followed label writes no row"
    );
}

/// An identity hosted on its first use is created by its host's own spawn,
/// outside the declared apply, so it is seated with the labels that spawn
/// states. A host that states the declared labels on its spawn
/// (`SpawnMemberSpec::seat_declared_labels`) seats them at once. This host
/// does not: the value its build gives a declared key stands until the
/// next apply, which keeps the member and sets the labels its declaration
/// names on its roster entry, beside the label only its build carried. The
/// row holds what the apply does for a member it did not seat.
///
/// RED: follow no label of a kept identity (return from
/// `MobActor::follow_declared_labels` at once): the hosted member keeps the
/// group its host's spawn gave it after the next apply.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_identity_hosted_on_its_first_use_takes_its_declared_labels_at_the_next_apply() {
    let _serial = lock_real_comms_tests();
    let definition = with_unique_mob_id(
        sample_definition_with_external_backend(),
        "apply-labels-hosted",
    );
    let mob_id = definition.id.clone();
    let storage = MobStorage::in_memory();
    let (handle, _service) =
        create_test_mob_with_real_comms_and_storage(definition, storage.clone()).await;
    let external =
        spawn_live_external_peer(&test_comms_name_for(&mob_id, "worker", "hosted")).await;
    let mut spec = SpawnMemberSpec::host_root("worker", id("hosted"));
    spec.binding = Some(external.binding());
    spec.labels = Some(label_map(&[("built", "yes"), ("group", "Customized")]));
    let roster = || {
        DeclaredRoster::complete([DeclaredEntry::new(spec.clone())
            .with_declared_labels(label_map(&[("group", "Research")]))])
    };
    let labels = || async {
        handle
            .get_member(&id("hosted"))
            .await
            .expect("roster read")
            .expect("the member is seated")
            .labels
    };
    let declared_outcome = tokio::time::timeout(STEP, handle.apply_declared_roster(roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(
        matches!(
            declared_outcome.entries.get(&id("hosted")),
            Some(DeclaredEntryOutcome::HostedOnFirstUse)
        ),
        "{declared_outcome:?}"
    );

    // The host creates the member: its spawn holds the entry's custody and
    // carries the labels of the host's build.
    let owner_context = handle
        .create_generated_ops_owner_context_for_test()
        .await
        .expect("an owner context");
    handle
        .spawn_spec_receipt_with_owner_context(spec.clone().with_entry_custody(true), owner_context)
        .await
        .expect("the host's spawn creates the external member");
    assert_eq!(
        labels().await,
        label_map(&[("built", "yes"), ("group", "Customized")]),
        "the host's spawn seats its build's labels"
    );

    let kept = tokio::time::timeout(STEP, handle.apply_declared_roster(roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(
        matches!(
            kept.entries.get(&id("hosted")),
            Some(DeclaredEntryOutcome::Kept)
        ),
        "{kept:?}"
    );
    assert_eq!(
        labels().await,
        label_map(&[("built", "yes"), ("group", "Research")]),
        "the next apply sets the declared group and keeps the build's own label"
    );
    drop(external);
}

/// A label a declaration stops naming stays on the member until the apply
/// seats the identity again from its spec. What a declaration named when
/// its member was seated is recorded nowhere, so a key the declaration no
/// longer names is not told from one the host's build step set, and both
/// stay on a kept member. A seat the apply makes for the identity again
/// (here after its member was retired) is made from the declaration as it
/// stands then: the label the declaration stopped naming is not among its
/// labels.
///
/// RED: let a kept member read the labels its declaration names and no
/// others (replace the entry's labels in `Roster::follow_declared_labels`):
/// the label only the build step set goes with the one the declaration
/// stopped naming.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_label_a_declaration_stops_naming_stays_until_the_next_seat() {
    let mob = ApplyMob::new("apply-labels-removed").await;
    let first = [
        ("built", "yes"),
        ("group", "Research"),
        ("team", "Research"),
    ];
    let seated = mob
        .apply(roster_built_and_declared(
            "scout",
            &first,
            &[("group", "Research"), ("team", "Research")],
        ))
        .await;
    let (session, _) = seated_on(&seated, "scout").expect("the identity is seated");

    let kept = mob
        .apply(roster_declaring_labels("scout", &[("group", "Research")]))
        .await;
    assert!(
        matches!(answer(&kept, "scout"), DeclaredEntryOutcome::Kept),
        "{kept:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&first),
        "a kept member keeps every label its declaration does not name"
    );

    mob.wake("scout").await;
    tokio::time::timeout(STEP, mob.handle.retire(id("scout")))
        .await
        .expect("the retire answers")
        .expect("the host retires the member");
    assert!(!mob.is_member("scout").await);
    let next = [("built", "yes"), ("group", "Research")];
    let reseated = mob
        .apply(roster_built_and_declared(
            "scout",
            &next,
            &[("group", "Research")],
        ))
        .await;
    assert_eq!(
        seated_on(&reseated, "scout"),
        Some((session, None)),
        "the identity is seated again on its session: {reseated:?}"
    );
    assert_eq!(
        mob.labels("scout").await,
        label_map(&next),
        "the next seat carries the labels of the declaration as it stands"
    );
}

/// No member is built from a declaration of the identity's lifecycle facts
/// only. An identity no member holds, declared with its facts only, is
/// answered `BuildRequired`: no seat is taken, nothing materializes, and the
/// entry stays owed its seat. A seated identity declared with its facts only
/// keeps its seat, since its verdict builds nothing. Declared again with its
/// composed build, the owed identity is seated.
///
/// RED: drop the facts-only arm of the owed seat (seat a facts-only
/// declaration as a composed one): the identity is seated from its facts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declaration_of_facts_only_seats_no_member_and_answers_build_required() {
    let mob = ApplyMob::new("apply-facts-only").await;
    let seated = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    let (session, _) = seated_on(&seated, "kept").expect("the identity is seated");

    let outcome = mob
        .apply(DeclaredRoster::complete([
            declared_facts_only("kept"),
            declared_facts_only("owed"),
        ]))
        .await;
    assert!(
        matches!(answer(&outcome, "kept"), DeclaredEntryOutcome::Kept),
        "a verdict that builds nothing answers as for a composed declaration: {outcome:?}"
    );
    assert!(
        matches!(
            answer(&outcome, "owed"),
            DeclaredEntryOutcome::BuildRequired
        ),
        "{outcome:?}"
    );
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(
        !mob.is_member("owed").await,
        "no member is seated from facts only"
    );
    assert_eq!(mob.materialization("owed"), None, "nothing materializes");
    assert_eq!(
        mob.standing("owed"),
        Some(EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)),
        "the entry stays owed its seat"
    );
    assert_eq!(mob.session("kept").await, session);
    assert_eq!(mob.generation("kept").await, Some(Generation::new(0)));

    let composed = mob
        .apply(DeclaredRoster::complete([
            declared("kept"),
            declared("owed"),
        ]))
        .await;
    assert!(
        matches!(seated_on(&composed, "owed"), Some((_, None))),
        "declared again with its composed build, the identity is seated: {composed:?}"
    );
    assert!(mob.is_member("owed").await);
}

/// A first-boot `Fresh` request starts its identity's fresh life with a seat
/// or a rotation built from the spec. Declared with their facts only, an
/// unseated identity and a seated member both answer `BuildRequired`: the
/// seated member keeps its session, the unseated identity keeps its archived
/// session record, neither request is carried out, and both still owe their
/// first-boot preparation. Declared again with their composed builds, both
/// start their fresh lives and the host consumes both requests.
///
/// RED: drop the facts-only arm of the seated member's fresh life (rotate a
/// facts-only declaration as a composed one): the seated member starts its
/// fresh life from its facts, and its request is carried out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_request_declared_with_facts_only_starts_no_fresh_life() {
    let mut mob = ApplyMob::new("apply-facts-only-fresh").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("fresh-unseated"),
            declared("fresh-seated"),
        ]))
        .await;
    let (unseated_session, _) = seated_on(&seated, "fresh-unseated").expect("seated");
    let (seated_session, _) = seated_on(&seated, "fresh-seated").expect("seated");
    mob.wake("fresh-unseated").await;
    mob.apply(DeclaredRoster::complete([declared("fresh-seated")]))
        .await;
    assert_eq!(
        mob.archived_record("fresh-unseated"),
        Some(dsl::SessionId::from_domain(&unseated_session))
    );
    mob.restart_host_pending(&["fresh-unseated", "fresh-seated"])
        .await;
    let requests = |roster: DeclaredRoster| {
        roster
            .with_first_boot_request("fresh-unseated", FirstBootRequest::Fresh)
            .with_first_boot_request("fresh-seated", FirstBootRequest::Fresh)
    };

    let facts_only = mob
        .apply(requests(DeclaredRoster::complete([
            declared_facts_only("fresh-unseated"),
            declared_facts_only("fresh-seated"),
        ])))
        .await;
    for name in ["fresh-unseated", "fresh-seated"] {
        assert!(
            matches!(
                answer(&facts_only, name),
                DeclaredEntryOutcome::BuildRequired
            ),
            "{name}: {facts_only:?}"
        );
        assert_eq!(
            mob.preparation_owed(name),
            Some(dsl::HostPreparationCause::FirstBootRow),
            "{name}: the request is left to the host"
        );
    }
    assert!(
        facts_only.first_boot_requests_carried_out.is_empty(),
        "{facts_only:?}"
    );
    assert_eq!(
        mob.session("fresh-seated").await,
        seated_session,
        "nothing is rotated"
    );
    assert_eq!(
        mob.archived_record("fresh-unseated"),
        Some(dsl::SessionId::from_domain(&unseated_session)),
        "the archived session record is kept"
    );

    let fresh = mob
        .apply(requests(DeclaredRoster::complete([
            declared("fresh-unseated"),
            declared("fresh-seated"),
        ])))
        .await;
    for (name, previous) in [
        ("fresh-unseated", &unseated_session),
        ("fresh-seated", &seated_session),
    ] {
        let session = match answer(&fresh, name) {
            DeclaredEntryOutcome::FreshLife { session_id } => session_id.clone(),
            other => panic!("{name} starts its fresh life: {other:?}"),
        };
        assert_ne!(&session, previous, "{name}");
    }
    assert_eq!(
        fresh.first_boot_requests_carried_out,
        BTreeSet::from([id("fresh-unseated"), id("fresh-seated")]),
        "{fresh:?}"
    );
}

/// A rotation onto a fresh session builds the member's next incarnation
/// from the spec: on a service whose member sessions live in memory only, a
/// seated member declared under another role is rotated. Declared under the
/// other role with its lifecycle facts only, it answers `BuildRequired` and
/// keeps its session, its generation and its role. Declared again with its
/// composed build, it is rotated onto a fresh session under the declared
/// role.
///
/// RED: drop the facts-only arm of the rotation (rotate a facts-only
/// declaration as a composed one): the member is rotated from its facts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_declared_with_facts_only_rotates_no_member() {
    let mob = ApplyMob::new("apply-facts-only-rotation").await;
    let seated = mob
        .apply(DeclaredRoster::complete([declared("rotating")]))
        .await;
    let (session, _) = seated_on(&seated, "rotating").expect("the identity is seated");
    mob.service.keep_member_sessions_in_memory();
    let moved = || declared_as("rotating", "lead", crate::MobRuntimeMode::TurnDriven);

    let facts_only = mob
        .apply(DeclaredRoster::complete([
            moved().with_build(DeclaredBuild::FactsOnly)
        ]))
        .await;
    assert!(
        matches!(
            answer(&facts_only, "rotating"),
            DeclaredEntryOutcome::BuildRequired
        ),
        "{facts_only:?}"
    );
    assert_eq!(mob.session("rotating").await, session, "nothing is rotated");
    assert_eq!(
        mob.role("rotating").await,
        Some(ProfileName::from("worker"))
    );
    assert_eq!(mob.generation("rotating").await, Some(Generation::new(0)));

    let rotated = mob.apply(DeclaredRoster::complete([moved()])).await;
    let fresh = match answer(&rotated, "rotating") {
        DeclaredEntryOutcome::RoleRotated { session_id } => session_id.clone(),
        other => panic!("declared with its composed build, the member is rotated: {other:?}"),
    };
    assert_ne!(fresh, session);
    assert_eq!(mob.session("rotating").await, fresh);
    assert_eq!(mob.role("rotating").await, Some(ProfileName::from("lead")));
}

/// A first-boot `Resume` request seats its unseated identity on the session
/// it names, a seat built from the spec. Declared with its lifecycle facts
/// only, the identity answers `BuildRequired`: nothing is seated, no session
/// is created, the request is not carried out, and the identity still owes
/// its first-boot preparation. Declared again with its composed build, it is
/// seated on the request's session, which carries the request out.
///
/// RED (`RED-S0-seat-arm.patch`): drop the facts-only arm of the owed seat:
/// the identity is seated from its facts, and the request is carried out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_boot_resume_declared_with_facts_only_seats_nothing() {
    let mob = ApplyMob::host_pending("apply-facts-only-resume", &["imported"]).await;
    let committed = SessionId::new();
    mob.service
        .replace_persisted_session(Session::with_id(committed.clone()))
        .await;
    let resume = |roster: DeclaredRoster| {
        roster.with_first_boot_request(
            "imported",
            FirstBootRequest::Resume {
                session_id: committed.clone(),
            },
        )
    };

    let facts_only = mob
        .apply(resume(DeclaredRoster::complete([declared_facts_only(
            "imported",
        )])))
        .await;
    assert!(
        matches!(
            answer(&facts_only, "imported"),
            DeclaredEntryOutcome::BuildRequired
        ),
        "{facts_only:?}"
    );
    assert!(
        facts_only.first_boot_requests_carried_out.is_empty(),
        "{facts_only:?}"
    );
    assert!(!mob.is_member("imported").await, "nothing is seated");
    assert_eq!(
        mob.preparation_owed("imported"),
        Some(dsl::HostPreparationCause::FirstBootRow),
        "the request is left to the host"
    );
    assert!(
        mob.service.recorded_create_requests().await.is_empty(),
        "no session was created"
    );

    let composed = mob
        .apply(resume(DeclaredRoster::complete([declared("imported")])))
        .await;
    assert_eq!(
        seated_on(&composed, "imported"),
        Some((committed.clone(), None)),
        "{composed:?}"
    );
    assert_eq!(
        composed.first_boot_requests_carried_out,
        BTreeSet::from([id("imported")]),
        "{composed:?}"
    );
    assert_eq!(mob.preparation_owed("imported"), None);
}

/// On a service whose member sessions live in memory only, a change of the
/// runtime mode alone moves the member onto a fresh session: a rotation
/// built from the spec. Declared with its lifecycle facts only, the member
/// answers `BuildRequired` and keeps its session and its generation.
/// Declared again with its composed build, it is rotated onto a fresh
/// session.
///
/// RED (`RED-S0-rotation-arm.patch`): drop the facts-only arm of the
/// rotation: the member is rotated from its facts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_change_declared_with_facts_only_on_memory_only_sessions_rotates_no_member() {
    let mob = ApplyMob::new("apply-facts-only-mode-rotation").await;
    let seated = mob
        .apply(DeclaredRoster::complete([declared("moded")]))
        .await;
    let (session, _) = seated_on(&seated, "moded").expect("the identity is seated");
    mob.service.keep_member_sessions_in_memory();
    let moved = || declared_as("moded", "worker", crate::MobRuntimeMode::AutonomousHost);

    let facts_only = mob
        .apply(DeclaredRoster::complete([
            moved().with_build(DeclaredBuild::FactsOnly)
        ]))
        .await;
    assert!(
        matches!(
            answer(&facts_only, "moded"),
            DeclaredEntryOutcome::BuildRequired
        ),
        "{facts_only:?}"
    );
    assert_eq!(mob.session("moded").await, session, "nothing is rotated");
    assert_eq!(mob.generation("moded").await, Some(Generation::new(0)));

    let rotated = mob.apply(DeclaredRoster::complete([moved()])).await;
    match answer(&rotated, "moded") {
        DeclaredEntryOutcome::RoleRotated { session_id } => assert_ne!(session_id, &session),
        other => panic!("declared with its composed build, the member is rotated: {other:?}"),
    }
}

/// A restamp of the runtime mode on the member's own session builds nothing
/// from the spec: the session keeps the build inputs its seat recorded.
/// Declared with its lifecycle facts only, the member is restamped as for a
/// composed declaration, at its next generation on its own session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_restamp_declared_with_facts_only_goes_ahead() {
    let mob = ApplyMob::new("apply-facts-only-restamp").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared("restamped")]))
        .await;
    let (session, _) = seated_on(&seated, "restamped").expect("the identity is seated");
    mob.wake("restamped").await;

    let restamped = mob
        .apply_settled(
            DeclaredRoster::partial([declared_as(
                "restamped",
                "worker",
                crate::MobRuntimeMode::AutonomousHost,
            )
            .with_build(DeclaredBuild::FactsOnly)]),
            "restamped",
        )
        .await;
    assert!(
        matches!(
            answer(&restamped, "restamped"),
            DeclaredEntryOutcome::Restamped { generation } if *generation == Generation::new(1)
        ),
        "{restamped:?}"
    );
    assert_eq!(mob.session("restamped").await, session);
}

/// `name` declared as a turn-driven `role` member whose spec names `desk`
/// as its context: a build input the member's builds apply.
fn declared_with_desk(name: &str, role: &str, desk: &str) -> DeclaredEntry {
    let mut entry = declared_as(name, role, crate::MobRuntimeMode::TurnDriven);
    entry.spec.context = Some(serde_json::json!({ "desk": desk }));
    entry
}

/// The context of the last build that `mob`'s session service ran on
/// `session`.
async fn last_build_context(mob: &ApplyMob, session: &SessionId) -> Option<serde_json::Value> {
    mob.service
        .recorded_create_requests()
        .await
        .into_iter()
        .rfind(|build| &build.session_id == session)
        .expect("a build ran on the session")
        .app_context
}

/// A role migration seats the member's successor under the new role on the
/// member's own session, built from the spec's build inputs. Declared with
/// its lifecycle facts only, the migration takes no member step: the
/// identity answers `BuildRequired`, and its member keeps its role, its
/// generation and its session. Declared with its composed build, the same
/// migration goes ahead.
///
/// RED (`RED-P24-facts-only-migrates.patch`): drop the role migration's
/// facts-only arm: the member is migrated from facts only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_migration_declared_with_facts_only_migrates_no_member() {
    let mob = ApplyMob::new("apply-facts-only-migration").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared("migrating")]))
        .await;
    let (session, _) = seated_on(&seated, "migrating").expect("the identity is seated");
    mob.wake("migrating").await;
    let moved = |build: DeclaredBuild| {
        DeclaredRoster::partial([declared_as(
            "migrating",
            "lead",
            crate::MobRuntimeMode::TurnDriven,
        )
        .with_build(build)])
        .with_role_migration("migrating", "worker")
    };

    let facts_only = mob.apply(moved(DeclaredBuild::FactsOnly)).await;
    assert!(
        matches!(
            answer(&facts_only, "migrating"),
            DeclaredEntryOutcome::BuildRequired
        ),
        "{facts_only:?}"
    );
    let member = mob
        .handle
        .get_member(&id("migrating"))
        .await
        .expect("roster read")
        .expect("the member is seated");
    assert_eq!(
        (member.role.as_str(), member.generation),
        ("worker", Generation::new(0)),
        "no member step was taken"
    );
    assert_eq!(mob.session("migrating").await, session);

    let migrated = mob
        .apply_settled(moved(DeclaredBuild::Composed), "migrating")
        .await;
    assert!(
        matches!(
            answer(&migrated, "migrating"),
            DeclaredEntryOutcome::RoleMigrated { generation } if *generation == Generation::new(1)
        ),
        "{migrated:?}"
    );
    assert_eq!(mob.session("migrating").await, session);
}

/// A role migration carries the spec's build inputs to the successor: its
/// build on the member's own session, under the new role, applies the
/// declared context, as a resume of the session built from that spec does,
/// and never the context the session's earlier build recorded.
///
/// RED (`RED-P24-build-not-carried.patch`): the migration's request carries
/// no build: the successor's build keeps the context the session recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_migration_carries_its_declared_build_to_the_successor() {
    let mob = ApplyMob::new("apply-migration-build").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared_with_desk(
            "migrating",
            "worker",
            "north",
        )]))
        .await;
    let (session, _) = seated_on(&seated, "migrating").expect("the identity is seated");
    mob.wake("migrating").await;
    assert_eq!(
        last_build_context(&mob, &session).await,
        Some(serde_json::json!({ "desk": "north" })),
        "the first build applies the seat's context"
    );

    let migrated = mob
        .apply_settled(
            DeclaredRoster::partial([declared_with_desk("migrating", "lead", "south")])
                .with_role_migration("migrating", "worker"),
            "migrating",
        )
        .await;
    assert!(
        matches!(
            answer(&migrated, "migrating"),
            DeclaredEntryOutcome::RoleMigrated { generation } if *generation == Generation::new(1)
        ),
        "{migrated:?}"
    );
    mob.wake("migrating").await;
    assert_eq!(
        last_build_context(&mob, &session).await,
        Some(serde_json::json!({ "desk": "south" })),
        "the successor builds with the declared context"
    );
    assert_eq!(mob.session("migrating").await, session);
}

/// The build a role migration carries is journaled with the successor's
/// seat: a restart before the successor's first build replays it, and that
/// build applies the declared context.
///
/// RED (`RED-P24-build-not-carried.patch`): the successor's row journals no
/// build, and its build after the restart keeps the context the session
/// recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_migrations_build_reaches_the_successor_after_a_restart() {
    let mut mob = ApplyMob::new("apply-migration-build-restart").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared_with_desk(
            "migrating",
            "worker",
            "north",
        )]))
        .await;
    let (session, _) = seated_on(&seated, "migrating").expect("the identity is seated");
    mob.wake("migrating").await;
    let migrated = mob
        .apply_settled(
            DeclaredRoster::partial([declared_with_desk("migrating", "lead", "south")])
                .with_role_migration("migrating", "worker"),
            "migrating",
        )
        .await;
    assert!(
        matches!(
            answer(&migrated, "migrating"),
            DeclaredEntryOutcome::RoleMigrated { .. }
        ),
        "{migrated:?}"
    );

    mob.restart().await;
    mob.wake("migrating").await;
    assert_eq!(
        last_build_context(&mob, &session).await,
        Some(serde_json::json!({ "desk": "south" })),
        "the replayed successor builds with the declared context"
    );
    assert_eq!(mob.generation("migrating").await, Some(Generation::new(1)));
}

/// A host that names its identities in a form no member id can spell seats
/// each under the identity's member id in the one encoding of a name into a
/// member id, and labels the member with the identity. A legacy member so
/// seated and so labelled, with no durable-identity marker, is adopted by
/// the declared apply that lists its member id, and keeps its seat.
///
/// RED: compare the label with the member id byte for byte (drop the
/// encoded comparison from `names_member_id`): the member is no legacy
/// member, and the apply refuses its name `NameHeldByWorker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_labelled_with_the_identity_its_id_encodes_is_adopted() {
    let mob = ApplyMob::new("apply-encoded-label").await;
    let member_id = crate::ids::member_id_for_name("team:alice").into_owned();
    mob.handle
        .spawn_spec(identity_labelled(&member_id, "team:alice"))
        .await
        .expect("a legacy host's member, labelled with its identity");
    let session = mob.session(&member_id).await;

    let outcome = mob
        .apply(DeclaredRoster::partial([declared(&member_id)]))
        .await;
    assert!(
        matches!(answer(&outcome, &member_id), DeclaredEntryOutcome::Kept),
        "{outcome:?}"
    );
    assert!(
        matches!(mob.standing(&member_id), Some(EntryStanding::Seated(_))),
        "the member is adopted as its identity's entry"
    );
    assert_eq!(mob.session(&member_id).await, session);
    assert_eq!(mob.generation(&member_id).await, Some(Generation::new(0)));
}

/// A raw member a host spawned under an identity's member id refuses that
/// identity (`NameHeldByWorker`). Once the host spawns the member again
/// labelled with the identity it names, the identity no member id can
/// spell, the next apply adopts it, on the session it was spawned on.
///
/// RED: compare the label with the member id byte for byte (drop the
/// encoded comparison from `names_member_id`): the labelled member is still
/// refused `NameHeldByWorker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_raw_member_is_adopted_once_its_host_labels_it_with_the_identity() {
    let mob = ApplyMob::new("apply-labelled-raw").await;
    let member_id = crate::ids::member_id_for_name("team:bob").into_owned();
    mob.handle
        .spawn_spec(worker_spec(&member_id))
        .await
        .expect("a host's raw member under the identity's member id");
    let roster = || DeclaredRoster::partial([declared(&member_id)]);

    let refused = mob.apply(roster()).await;
    assert!(
        matches!(
            answer(&refused, &member_id),
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NameHeldByWorker
            }
        ),
        "{refused:?}"
    );

    tokio::time::timeout(STEP, mob.handle.retire(id(&member_id)))
        .await
        .expect("the retirement answers")
        .expect("the host retires its raw member");
    // Wait for the retirement's end, not only for the member to leave the
    // listing, which a retiring member does at once.
    mob.retirement_ended(&member_id).await;
    mob.handle
        .spawn_spec(identity_labelled(&member_id, "team:bob"))
        .await
        .expect("the host spawns it again, labelled with the identity");
    let session = mob.session(&member_id).await;

    let adopted = mob.apply(roster()).await;
    assert!(
        matches!(answer(&adopted, &member_id), DeclaredEntryOutcome::Kept),
        "{adopted:?}"
    );
    assert!(
        matches!(mob.standing(&member_id), Some(EntryStanding::Seated(_))),
        "the labelled member is adopted as its identity's entry"
    );
    assert_eq!(
        mob.session(&member_id).await,
        session,
        "the adoption keeps the session"
    );
}

/// An identity whose name begins with the encoding's marker is seated under
/// its member id in the one encoding (`mk--ops` as `mk--mk--ops`), and its
/// legacy label spells the identity. Such a legacy member, labelled and with
/// no durable-identity marker, is adopted by the declared apply that lists
/// its member id, and keeps its seat.
///
/// RED (`RED-F2-decoded-label.patch`): decode the label as if it were a
/// member id: the label names no member, and the apply refuses the name
/// `NameHeldByWorker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_labelled_with_a_marker_prefixed_identity_is_adopted() {
    let mob = ApplyMob::new("apply-marker-label").await;
    let member_id = crate::ids::member_id_for_name("mk--ops").into_owned();
    assert_eq!(member_id, "mk--mk--ops");
    mob.handle
        .spawn_spec(identity_labelled(&member_id, "mk--ops"))
        .await
        .expect("a legacy host's member, labelled with its identity");
    let session = mob.session(&member_id).await;

    let outcome = mob
        .apply(DeclaredRoster::partial([declared(&member_id)]))
        .await;
    assert!(
        matches!(answer(&outcome, &member_id), DeclaredEntryOutcome::Kept),
        "{outcome:?}"
    );
    assert!(
        matches!(mob.standing(&member_id), Some(EntryStanding::Seated(_))),
        "the member is adopted as its identity's entry"
    );
    assert_eq!(mob.session(&member_id).await, session);
}

/// A legacy label marks a member only when it names the member's own
/// identity: the label `mk--worker-1` names the identity `mk--worker-1`,
/// seated as `mk--mk--worker-1`, never the member `worker-1`. A complete
/// roster that does not list `worker-1`, a member with the durable-identity
/// marker and that label, leaves it as it is: it carries one legacy mark.
///
/// RED (`RED-F2-decoded-label.patch`): decode the label as if it were a
/// member id: the label names `worker-1`, the member carries both marks, and
/// the complete roster retires it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_label_naming_another_identity_never_marks_a_member() {
    let mob = ApplyMob::new("apply-marker-label-other").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled(
            "worker-1",
            "mk--worker-1",
        )))
        .await
        .expect("a member its host marked, labelled with another identity");
    let session = mob.session("worker-1").await;

    let outcome = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(mob.is_member("worker-1").await, "the member keeps serving");
    assert_eq!(mob.standing("worker-1"), None, "it is no entry");
    assert_eq!(mob.session("worker-1").await, session);
    assert!(
        retirement_causes(&mob.journal().await).is_empty(),
        "nothing is retired"
    );
}

/// A legacy label marks a member only when it names the member's own
/// identity: the label `mk--worker-1` names the identity `mk--worker-1`,
/// seated as `mk--mk--worker-1`, never the member `worker-1`. A declared
/// apply that lists `worker-1`, a raw member with that label and no
/// durable-identity marker, refuses the name `NameHeldByWorker` and leaves
/// the member as it is.
///
/// RED (`RED-F2-decoded-label.patch`): decode the label as if it were a
/// member id: the label names `worker-1`, the member is a legacy member, and
/// the apply adopts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listed_member_labelled_with_another_identity_is_refused() {
    let mob = ApplyMob::new("apply-marker-label-other").await;
    mob.handle
        .spawn_spec(identity_labelled("worker-1", "mk--worker-1"))
        .await
        .expect("a host's raw member, labelled with another identity");
    let session = mob.session("worker-1").await;

    let outcome = mob
        .apply(DeclaredRoster::partial([declared("worker-1")]))
        .await;
    assert!(
        matches!(
            answer(&outcome, "worker-1"),
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NameHeldByWorker
            }
        ),
        "{outcome:?}"
    );
    assert!(mob.is_member("worker-1").await, "the member keeps serving");
    assert_eq!(mob.standing("worker-1"), None, "it is no entry");
    assert_eq!(mob.session("worker-1").await, session);
}

/// A member a legacy host seated under its identity before identity
/// entries existed (its spawn row carries the durable-identity marker and
/// the legacy label naming it), whose identity the roster dropped before the
/// host first applied it, is no entry and is not listed. A complete roster
/// adopts it and its seal unlists the entry: the member is retired, the
/// retirement journals the cause `Unlisted`, and the listed identity is
/// seated.
///
/// RED (`RED-F1-unlisted-adoption-r3.patch`): drop the complete apply's
/// offer of its unlisted legacy members to MobMachine: the member is no
/// entry, the seal leaves it, and it keeps serving as a worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_retires_an_unlisted_legacy_member_with_both_marks() {
    let mob = ApplyMob::new("apply-unlisted-legacy").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled("dropped", "dropped")))
        .await
        .expect("a legacy host's member, marked and labelled");

    let outcome = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(
        matches!(seated_on(&outcome, "kept"), Some((_, None))),
        "{outcome:?}"
    );
    assert!(
        matches!(
            outcome.unlisted.get(&id("dropped")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{outcome:?}"
    );
    assert!(!mob.is_member("dropped").await, "the member is retired");
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("dropped"), Some(MemberRetirementCause::Unlisted))],
        "one retirement, of the unlisted entry"
    );
}

/// A complete roster leaves a member it does not list that carries one
/// legacy mark only: the durable-identity marker alone (a member its host
/// marked and keeps), or the legacy label naming it alone (a raw member its
/// host labelled). Neither is adopted, unlisted or retired; both keep their
/// sessions and generations.
///
/// RED (`RED-F1-either-candidate-r3.patch`): observe an unlisted member
/// with either mark as carrying both: MobMachine adopts both members, and
/// the seal retires both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_leaves_an_unlisted_member_with_one_legacy_mark() {
    let mob = ApplyMob::new("apply-unlisted-one-mark").await;
    mob.handle
        .spawn_spec(durably_marked(worker_spec("marked")))
        .await
        .expect("a member its host marked");
    mob.handle
        .spawn_spec(identity_labelled("labelled", "labelled"))
        .await
        .expect("a member its host labelled");
    let sessions = [mob.session("marked").await, mob.session("labelled").await];

    let outcome = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    for (name, session) in ["marked", "labelled"].into_iter().zip(sessions) {
        assert!(mob.is_member(name).await, "{name}");
        assert_eq!(mob.standing(name), None, "{name} is no entry");
        assert_eq!(mob.session(name).await, session, "{name}");
        assert_eq!(
            mob.generation(name).await,
            Some(Generation::new(0)),
            "{name}"
        );
    }
    assert!(
        retirement_causes(&mob.journal().await).is_empty(),
        "nothing is retired"
    );
}

/// A partial roster adopts no member it does not list: a member with both
/// legacy marks keeps serving as it is, no entry, and nothing is retired.
///
/// RED (`RED-F1-partial-adopts-r3.patch`): offer the unlisted legacy
/// members to MobMachine on every apply, partial ones included: the member
/// is adopted as an entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partial_roster_adopts_no_unlisted_legacy_member() {
    let mob = ApplyMob::new("apply-partial-unlisted-legacy").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled("dropped", "dropped")))
        .await
        .expect("a legacy host's member, marked and labelled");
    let session = mob.session("dropped").await;

    let outcome = mob.apply(DeclaredRoster::partial([declared("kept")])).await;
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(mob.is_member("dropped").await, "the member keeps serving");
    assert_eq!(mob.standing("dropped"), None, "it is no entry");
    assert_eq!(mob.session("dropped").await, session);
    assert!(
        retirement_causes(&mob.journal().await).is_empty(),
        "nothing is retired"
    );
}

/// A member a host adopted (its identity intent row names it) is the
/// host's, whatever its marks: a complete roster that does not list it
/// leaves it as it is, though its spawn row carries both legacy marks. An
/// adoption needs a persistent session runtime and states the member's
/// labels, so Core realizes the adopted member again with both marks.
///
/// RED (`RED-F1-intent-ignored-r3.patch`): drop the intent row from the
/// adoption's observation: the host-adopted member is adopted, unlisted and
/// retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_leaves_an_unlisted_host_adopted_member_with_both_marks() {
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let storage = MobStorage::in_memory();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-unlisted-host-adopted"),
        storage.clone(),
    )
    .with_session_service(service)
    .create()
    .await
    .expect("create the mob");
    let spec = durably_marked(identity_labelled("adopted", "adopted"));
    let labels = spec.labels.clone();
    handle
        .spawn_spec(spec)
        .await
        .expect("a member with both legacy marks");
    let session = handle
        .resolve_bridge_session_id(&id("adopted"))
        .await
        .expect("a session-backed member");
    super::member_history::adopt_existing_labelled_member(
        &handle,
        &id("adopted"),
        &session,
        "worker",
        labels,
    )
    .await;
    super::member_history::await_adoption_convergence(&handle, &id("adopted")).await;
    // The member Core realized for the adoption still carries both legacy
    // marks, and the host's intent row names it: it is left as it is for the
    // row alone, not for want of a mark.
    let history = handle
        .member_binding_history()
        .await
        .expect("Core's member history");
    let adopted = history
        .last_binding(&id("adopted"))
        .expect("Core binds the adopted member");
    assert!(
        matches!(
            adopted.continuity_intent(),
            SpawnContinuityIntent::DurableIdentity { .. }
        ),
        "the adopted member carries the durable-identity marker: {adopted:?}"
    );
    assert_eq!(
        adopted
            .labels()
            .get(crate::runtime::identity_entry::LEGACY_IDENTITY_LABEL)
            .map(String::as_str),
        Some("adopted"),
        "the adopted member carries the identity's label: {adopted:?}"
    );
    assert!(
        matches!(
            adopted.identity_management(),
            crate::MemberIdentityManagement::IntentManaged
        ),
        "the host's intent row names the member: {adopted:?}"
    );

    let outcome = tokio::time::timeout(STEP, handle.apply_declared_roster(empty_roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(
        handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id("adopted")),
        "the host's member keeps serving"
    );
    let journal = storage
        .events
        .poll(0, usize::MAX)
        .await
        .expect("read the journal");
    assert!(
        !retirement_causes(&journal)
            .iter()
            .any(|(_, cause)| *cause == Some(MemberRetirementCause::Unlisted)),
        "nothing is unlisted"
    );
}

/// A host's adoption that the complete roster's history read did not see
/// keeps the host's member. The pass reads the member binding history once,
/// before its unlisted members' steps; a host that adopts an unlisted member
/// after that read (its intent row names the member, and the member's
/// generation has not moved yet) leaves the pass with an observation of the
/// member without the intent row. The row commits the host's adoption, then
/// has the pass observe the member as such an earlier read does
/// (`legacy_observation_hold::force_no_intent_row`): the legacy adoption reads
/// the host's intent row in its own step, so MobMachine leaves the member as
/// it is: the identity is no identity entry, and the seal retires nothing.
///
/// RED (before the step reads the intent row): MobMachine decides on the
/// pass's observation alone and adopts the host's member as a Declared
/// identity entry (`AdoptedUnlisted`). The seal, which reads the pass's own
/// history read, then spares that entry only when the read already names
/// the host's intent row (as it does here); otherwise it retires the host's
/// member with the cause `Unlisted`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_adoption_the_pass_read_missed_keeps_the_member() {
    use crate::runtime::handle::legacy_observation_hold;
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let storage = MobStorage::in_memory();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-unlisted-adoption-missed"),
        storage.clone(),
    )
    .with_session_service(service)
    .create()
    .await
    .expect("create the mob");
    let spec = durably_marked(identity_labelled("missed", "missed"));
    let labels = spec.labels.clone();
    handle
        .spawn_spec(spec)
        .await
        .expect("a member with both legacy marks");
    let session = handle
        .resolve_bridge_session_id(&id("missed"))
        .await
        .expect("a session-backed member");
    super::member_history::adopt_existing_labelled_member(
        &handle,
        &id("missed"),
        &session,
        "worker",
        labels,
    )
    .await;
    super::member_history::await_adoption_convergence(&handle, &id("missed")).await;
    assert!(
        matches!(
            handle
                .member_binding_history()
                .await
                .expect("Core's member history")
                .identity_management(&id("missed")),
            crate::MemberIdentityManagement::IntentManaged
        ),
        "the host's intent row names the member"
    );

    // The pass observes the member as a history read before the adoption.
    legacy_observation_hold::force_no_intent_row(&id("missed"), 1);
    let outcome = tokio::time::timeout(STEP, handle.apply_declared_roster(empty_roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(
        crate::runtime::identity_entry::machine_entry_origin(
            &handle.machine_state_watch_rx.borrow(),
            &id("missed"),
        )
        .is_none(),
        "MobMachine adopted nothing: the identity is no identity entry"
    );
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(
        handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id("missed")),
        "the host's member keeps serving"
    );
    let journal = storage
        .events
        .poll(0, usize::MAX)
        .await
        .expect("read the journal");
    assert!(
        !retirement_causes(&journal)
            .iter()
            .any(|(_, cause)| *cause == Some(MemberRetirementCause::Unlisted)),
        "nothing is unlisted"
    );
}

/// A host's adoption of a declared identity entry takes the entry over. The
/// identity reconciler marks the entry (`TakeOverIdentityEntry`) before it
/// retires the member to materialize it again under the host's intent; that
/// retirement's start row records the cause `HostAdopted`, and its end ends
/// the entry and keeps the machine topology for the host's member, which
/// the reconciler materializes again on its own session, as no entry. A
/// complete roster that still lists the identity is then answered for it as
/// a host-adopted identity and changes nothing.
///
/// RED: let the reconciler retire the member without the takeover (the
/// entry unmarked): MobMachine refuses the entry at the end of that
/// retirement, whose archive keeps the topology as a legacy fresh-life
/// respawn's does, and the adoption never converges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_adoption_of_a_declared_entry_ends_the_entry_and_its_member_stands() {
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let storage = MobStorage::in_memory();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-host-adopts-entry"),
        storage.clone(),
    )
    .with_session_service(service)
    .create()
    .await
    .expect("create the mob");
    handle
        .spawn_spec(worker_spec("taken").with_entry_custody(true))
        .await
        .expect("the host declares its entry");
    assert!(
        matches!(
            handle.identity_entry(&id("taken")),
            Ok(IdentityEntryRead::Entry(view)) if view.origin == crate::runtime::IdentityEntryOrigin::Declared
        ),
        "a declared entry before the adoption"
    );
    let session = handle
        .resolve_bridge_session_id(&id("taken"))
        .await
        .expect("a session-backed member");
    super::member_history::adopt_existing_member(&handle, &id("taken"), &session, "worker").await;
    super::member_history::await_adoption_convergence(&handle, &id("taken")).await;

    assert!(
        matches!(
            handle.identity_entry(&id("taken")),
            Ok(IdentityEntryRead::NotAnEntry { .. })
        ),
        "the adoption ended the entry: {:?}",
        handle.identity_entry(&id("taken"))
    );
    assert_eq!(
        handle.resolve_bridge_session_id(&id("taken")).await,
        Some(session),
        "the host's member serves on the member's own session"
    );
    let journal = storage
        .events
        .poll(0, usize::MAX)
        .await
        .expect("read the journal");
    assert_eq!(
        retirement_causes(&journal),
        vec![(id("taken"), Some(MemberRetirementCause::HostAdopted))],
        "the reconciler's retirement records the adoption's cause"
    );

    let outcome = tokio::time::timeout(
        STEP,
        handle.apply_declared_roster(DeclaredRoster::complete([declared("taken")])),
    )
    .await
    .expect("the apply answers")
    .expect("the apply runs");
    assert!(
        matches!(
            answer(&outcome, "taken"),
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::HostAdopted
            }
        ),
        "{outcome:?}"
    );
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(
        handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id("taken")),
        "the host's member keeps serving"
    );
}

/// A host's adoption of a declared identity entry no member holds takes the
/// entry over too. The host adopts the identity while its own retirement of
/// the entry's member is in flight, so the reconciler waits for that
/// retirement instead of taking the entry over: its end leaves the entry
/// unseated, owed its seat, with the host's intent row naming the identity
/// (the state an earlier build, whose adoption took no entry over, left
/// behind). The next start's reconcile (the stopped incarnation's lease let
/// go, as its expiry would) then finds no member: before it materializes the
/// host's member it asks MobMachine for the takeover
/// (`TakeOverIdentityEntry`), whose verdict ends the unseated entry, and the
/// member it spawns on the adopted session holds the name as no entry. No
/// retirement carries the adoption's cause: no member held the identity.
///
/// RED: let the reconciler materialize the member without the takeover:
/// MobMachine refuses the spawn of the entry's name (`IdentityMember`), the
/// reconcile backs off, and the adoption never converges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_adoption_of_an_unseated_declared_entry_ends_the_entry_and_materializes_its_member()
{
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let storage = MobStorage::in_memory();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-host-adopts-unseated-entry"),
        storage.clone(),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create the mob");
    handle
        .spawn_spec(worker_spec("unseated").with_entry_custody(true))
        .await
        .expect("the host declares its entry");
    let session = handle
        .resolve_bridge_session_id(&id("unseated"))
        .await
        .expect("a session-backed member");

    // The host retires the entry's member, and adopts the identity while
    // that retirement is in flight.
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unseated"),
        "retire-runtime-quiesce",
    );
    let retiring = {
        let handle = handle.clone();
        tokio::spawn(async move { handle.retire(id("unseated")).await })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the host's retirement is in flight");
    super::member_history::adopt_existing_member(&handle, &id("unseated"), &session, "worker")
        .await;
    hold.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retire answers")
        .expect("the retire task")
        .expect("the host's retirement ends");
    assert!(
        matches!(
            handle.identity_entry(&id("unseated")),
            Ok(IdentityEntryRead::Entry(view))
                if view.origin == crate::runtime::IdentityEntryOrigin::Declared
                    && view.standing == EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)
        ),
        "the host's retirement leaves a declared entry no member holds: {:?}",
        handle.identity_entry(&id("unseated"))
    );

    // The next start's reconcile takes the intent row up.
    let mob_id = handle.mob_id().clone();
    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
    // The stopped incarnation's reconcile claimed the identity's lease, and
    // its Shutdown kept it (no member held the identity): the next start
    // would wait out its TTL (`AwaitLease`). Let it go, as its expiry would.
    if let crate::identity::IdentityStoredObservation::Valid(record) = storage
        .identity
        .observe_identity_lease(&mob_id, &id("unseated"))
        .await
        .expect("read the identity lease")
        && let Some(held) = record.active
    {
        assert!(
            storage
                .identity
                .release_identity_lease(&mob_id, &id("unseated"), &held)
                .await
                .expect("release the lease"),
            "the stopped incarnation's lease is released"
        );
    }
    let handle = tokio::time::timeout(
        STEP,
        MobBuilder::for_resume(storage.clone())
            .with_session_service(service.clone())
            .notify_orchestrator_on_resume(false)
            .resume(),
    )
    .await
    .expect("the resume answers")
    .expect("resume the mob");
    super::member_history::await_adoption_convergence(&handle, &id("unseated")).await;

    assert!(
        matches!(
            handle.identity_entry(&id("unseated")),
            Ok(IdentityEntryRead::NotAnEntry { .. })
        ),
        "the takeover ended the entry: {:?}",
        handle.identity_entry(&id("unseated"))
    );
    assert!(
        handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id("unseated")),
        "the host's member materialized"
    );
    assert_eq!(
        handle.resolve_bridge_session_id(&id("unseated")).await,
        Some(session),
        "the host's member serves on the adopted session"
    );
    let journal = storage
        .events
        .poll(0, usize::MAX)
        .await
        .expect("read the journal");
    let causes = retirement_causes(&journal);
    assert!(
        causes
            .iter()
            .all(|(_, cause)| *cause != Some(MemberRetirementCause::HostAdopted)),
        "no retirement carries the adoption's cause: {causes:?}"
    );
    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the resumed mob down");
}

/// A complete roster's seal leaves an unseated declared entry a host's
/// intent row names as it is, whether the roster lists the identity or not:
/// the roster does not own it. The seal neither unlists the entry (which
/// would end the identity and its scoped tool grants) nor is refused for it.
/// The host adopts the identity while its own retirement of the entry's
/// member is in flight, so that retirement's end leaves the entry unseated,
/// owed its seat, with the host's intent row naming it, and an operator's
/// grant to the identity outlives that retirement. A complete roster that
/// does not list the identity then seals: the entry stands, unlisted by
/// nothing, and the grant stays active.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seal_leaves_an_unseated_entry_a_hosts_intent_row_names_and_its_grants() {
    use meerkat_core::tool_grant::{ToolGrantIssuer, ToolGrantSubject, ToolGrantTarget};
    use meerkat_runtime::tool_grant::{ToolGrantRequest, ToolGrantStatus, ToolGrantWindow};
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-seal-spares-intent-named"),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create the mob");
    handle
        .spawn_spec(worker_spec("named").with_entry_custody(true))
        .await
        .expect("the host declares its entry");
    let session = handle
        .resolve_bridge_session_id(&id("named"))
        .await
        .expect("a session-backed member");
    let runtime = service
        .canonical_runtime_adapter()
        .expect("the service's runtime");
    let subject = ToolGrantSubject::member(
        handle.mob_id().as_str(),
        &handle.live_incarnation(),
        "named",
    );
    let grant = runtime
        .grant_tool(
            ToolGrantRequest {
                subject: subject.clone(),
                target: ToolGrantTarget::Family {
                    family: "shell".to_string(),
                    names: std::iter::once(meerkat_core::types::ToolName::from("shell")).collect(),
                },
                issuer: ToolGrantIssuer::Operator {
                    caller: None,
                    decision_ref: None,
                },
                reason: None,
                window: ToolGrantWindow::For(Duration::from_mins(10)),
                run_scope: None,
            },
            None,
        )
        .await
        .expect("the identity is granted");

    // The host retires the entry's member, and adopts the identity while
    // that retirement is in flight.
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("named"),
        "retire-runtime-quiesce",
    );
    let retiring = {
        let handle = handle.clone();
        tokio::spawn(async move { handle.retire(id("named")).await })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the host's retirement is in flight");
    super::member_history::adopt_existing_member(&handle, &id("named"), &session, "worker").await;
    hold.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retire answers")
        .expect("the retire task")
        .expect("the host's retirement ends");
    let unseated_entry = |handle: &MobHandle| {
        matches!(
            handle.identity_entry(&id("named")),
            Ok(IdentityEntryRead::Entry(view))
                if view.origin == crate::runtime::IdentityEntryOrigin::Declared
                    && view.standing == EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)
        )
    };
    assert!(
        unseated_entry(&handle),
        "the host's retirement leaves a declared entry no member holds: {:?}",
        handle.identity_entry(&id("named"))
    );

    let outcome = tokio::time::timeout(STEP, handle.apply_declared_roster(empty_roster()))
        .await
        .expect("the apply answers")
        .expect("the seal is not refused for the entry");
    assert!(outcome.unlisted.is_empty(), "{outcome:?}");
    assert!(
        unseated_entry(&handle),
        "the entry a host's intent row names stands: {:?}",
        handle.identity_entry(&id("named"))
    );
    let listing = runtime
        .list_tool_grants(&subject, None)
        .await
        .expect("the identity's grants list");
    assert_eq!(listing.grants.len(), 1, "{listing:?}");
    assert_eq!(listing.grants[0].record.grant_id, grant.record.grant_id);
    assert_eq!(
        listing.grants[0].status,
        ToolGrantStatus::Active,
        "the identity keeps its grant"
    );
    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}

/// The control of the row above: the same unseated declared entry with no
/// host's intent row naming it is the roster's to end. A complete roster
/// that does not list it unlists it first, on the seal's own step, which
/// ends the identity and its scoped tool grant, and then seals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seal_unlists_an_unseated_entry_no_intent_row_names_first() {
    use meerkat_core::tool_grant::{ToolGrantIssuer, ToolGrantSubject, ToolGrantTarget};
    use meerkat_runtime::tool_grant::{ToolGrantRequest, ToolGrantStatus, ToolGrantWindow};
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "apply-seal-unlists-unnamed"),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create the mob");
    handle
        .spawn_spec(worker_spec("unnamed").with_entry_custody(true))
        .await
        .expect("the host declares its entry");
    let runtime = service
        .canonical_runtime_adapter()
        .expect("the service's runtime");
    let subject = ToolGrantSubject::member(
        handle.mob_id().as_str(),
        &handle.live_incarnation(),
        "unnamed",
    );
    let grant = runtime
        .grant_tool(
            ToolGrantRequest {
                subject: subject.clone(),
                target: ToolGrantTarget::Family {
                    family: "shell".to_string(),
                    names: std::iter::once(meerkat_core::types::ToolName::from("shell")).collect(),
                },
                issuer: ToolGrantIssuer::Operator {
                    caller: None,
                    decision_ref: None,
                },
                reason: None,
                window: ToolGrantWindow::For(Duration::from_mins(10)),
                run_scope: None,
            },
            None,
        )
        .await
        .expect("the identity is granted");
    tokio::time::timeout(STEP, handle.retire(id("unnamed")))
        .await
        .expect("the retire answers")
        .expect("the host retires the entry's member");
    assert!(
        matches!(
            handle.identity_entry(&id("unnamed")),
            Ok(IdentityEntryRead::Entry(view))
                if view.standing == EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)
        ),
        "the host's retirement leaves a declared entry no member holds: {:?}",
        handle.identity_entry(&id("unnamed"))
    );

    let outcome = tokio::time::timeout(STEP, handle.apply_declared_roster(empty_roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(
        matches!(
            outcome.unlisted.get(&id("unnamed")),
            Some(UnlistedEntryOutcome::Removed)
        ),
        "the seal's step unlists the entry first: {outcome:?}"
    );
    assert!(
        matches!(
            handle.identity_entry(&id("unnamed")),
            Ok(IdentityEntryRead::NotAnEntry { .. })
        ),
        "the entry ended: {:?}",
        handle.identity_entry(&id("unnamed"))
    );
    let listing = runtime
        .list_tool_grants(&subject, None)
        .await
        .expect("the identity's grants list");
    assert_eq!(listing.grants.len(), 1, "{listing:?}");
    assert_eq!(listing.grants[0].record.grant_id, grant.record.grant_id);
    assert_eq!(
        listing.grants[0].status,
        ToolGrantStatus::Revoked,
        "the unlist ended the identity's grant"
    );
    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}

/// The shape a host that names its identities in a form no member id can
/// spell leaves behind: the member id encodes the identity (`team:carol` as
/// `mk--team_ccarol`), the label spells the identity, and the spawn row
/// carries the durable-identity marker. A complete roster that no longer
/// lists the identity adopts the member, and its seal retires it.
///
/// RED (`RED-F2-byte-comparison.patch`): compare the label with the member
/// id byte for byte: the member carries one mark only, and it keeps serving.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_retires_an_unlisted_legacy_member_whose_id_encodes_its_identity() {
    let mob = ApplyMob::new("apply-unlisted-encoded-legacy").await;
    let member_id = crate::ids::member_id_for_name("team:carol").into_owned();
    mob.handle
        .spawn_spec(durably_marked(identity_labelled(&member_id, "team:carol")))
        .await
        .expect("a legacy host's member, marked and labelled with its identity");

    let outcome = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(
        matches!(
            outcome.unlisted.get(&id(&member_id)),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{outcome:?}"
    );
    assert!(!mob.is_member(&member_id).await, "the member is retired");
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id(&member_id), Some(MemberRetirementCause::Unlisted))]
    );
}

/// A legacy member adopted as an entry that no seal reached (the state a
/// crash between a complete roster's adoption and its seal leaves) comes
/// back from its adoption row after a restart, as an entry. A partial roster
/// that does not list it leaves it seated; the next complete roster unlists
/// the entry and retires the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_legacy_member_left_unsealed_is_retired_by_the_next_complete_roster() {
    let mut mob = ApplyMob::new("apply-adopted-unsealed").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled("left", "left")))
        .await
        .expect("a legacy host's member, marked and labelled");
    assert_eq!(
        mob.handle
            .adopt_legacy_identity_entry(&id("left"))
            .await
            .expect("the adoption answers"),
        crate::runtime::LegacyIdentityEntryAdoption::Adopted
    );
    mob.restart().await;
    assert!(
        matches!(mob.standing("left"), Some(EntryStanding::Seated(_))),
        "the adoption row restores the entry"
    );

    let partial = mob.apply(DeclaredRoster::partial([declared("kept")])).await;
    assert!(partial.unlisted.is_empty(), "{partial:?}");
    assert!(
        mob.is_member("left").await,
        "a partial roster unlists nothing"
    );

    let complete = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(
        matches!(
            complete.unlisted.get(&id("left")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{complete:?}"
    );
    assert!(!mob.is_member("left").await, "the member is retired");
}

/// An unlisted legacy member whose adoption fails (its incarnation kept
/// changing while it was observed) is answered `Failed` and left as it is:
/// it stays a member, no entry, and nothing is retired. The next complete
/// roster adopts it and retires it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlisted_legacy_member_whose_adoption_fails_is_answered_failed_and_stays() {
    use crate::runtime::handle::legacy_observation_hold;

    let mob = ApplyMob::new("apply-unlisted-adoption-fails").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled(
            "unlisted-stale",
            "unlisted-stale",
        )))
        .await
        .expect("a legacy host's member, marked and labelled");
    legacy_observation_hold::force_stale(&id("unlisted-stale"), 3);

    let failed = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(
        matches!(
            failed.unlisted.get(&id("unlisted-stale")),
            Some(UnlistedEntryOutcome::Failed {
                error: MobError::LifecycleOperationPending { .. }
            })
        ),
        "{failed:?}"
    );
    assert!(mob.is_member("unlisted-stale").await, "the member stays");
    assert_eq!(mob.standing("unlisted-stale"), None, "it is no entry");
    assert!(
        retirement_causes(&mob.journal().await).is_empty(),
        "nothing is retired"
    );

    let retired = mob
        .apply(DeclaredRoster::complete([declared("kept")]))
        .await;
    assert!(
        matches!(
            retired.unlisted.get(&id("unlisted-stale")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{retired:?}"
    );
}

/// An unlisted legacy member bound to no session (a peer the mob reaches at
/// its own endpoint, spawned with both legacy marks and named by no host's
/// intent row) is never adopted: an identity entry's member is local and
/// bound to a session. MobMachine answers it `RetireUnadopted`, and the
/// complete roster retires it through the ordinary retirement, at the
/// incarnation MobMachine decided on, answered `Retired`. It was no entry,
/// so its retirement records no cause, and its name is left free: no entry,
/// no mark and no reserved name, and a later roster that lists the identity
/// seats its entry.
///
/// RED (`RED-P35-unadopted-kept.patch`): leave a member MobMachine answers
/// `RetireUnadopted` as it is (the shape before MobMachine decided its
/// retirement): the roster answers it nothing, and it keeps serving.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_retires_an_unlisted_legacy_member_bound_to_no_session() {
    let _serial = lock_real_comms_tests();
    let (mob, owner_bridge_session_id) = ApplyMob::with_external_peers("apply-unlisted-peer").await;
    let external =
        spawn_live_external_peer(&test_comms_name_for(mob.handle.mob_id(), "worker", "peer")).await;
    let mut spec = durably_marked(identity_labelled("peer", "peer"));
    spec.binding = Some(external.binding());
    mob.handle
        .spawn_spec_receipt_with_generated_owner_context(spec, owner_bridge_session_id)
        .await
        .expect("a legacy host's peer, marked and labelled");
    assert_eq!(
        mob.handle.resolve_bridge_session_id(&id("peer")).await,
        None,
        "the peer is bound to no session"
    );

    let outcome = mob.apply(empty_roster()).await;
    assert!(
        matches!(
            outcome.unlisted.get(&id("peer")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{outcome:?}"
    );
    mob.retirement_ended("peer").await;
    assert!(!mob.is_member("peer").await, "the peer is retired");
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("peer"), None)],
        "one plain retirement: the peer was no entry"
    );
    assert!(
        matches!(
            mob.handle
                .identity_entry(&id("peer"))
                .expect("the entry read answers"),
            IdentityEntryRead::NotAnEntry { .. }
        ),
        "the name is no entry"
    );
    {
        let state = mob.handle.machine_state_watch_rx.borrow();
        let peer = dsl_id("peer");
        assert!(
            !state.identity_entry_origins.contains_key(&peer)
                && !state.identity_entry_retiring.contains(&peer)
                && !state.identity_entry_tombstones.contains(&peer),
            "MobMachine records no entry, mark or reserved name for it"
        );
    }

    let listed = mob
        .apply(DeclaredRoster::complete([declared("peer")]))
        .await;
    assert!(
        matches!(answer(&listed, "peer"), DeclaredEntryOutcome::Seated { .. }),
        "the free name seats its entry: {listed:?}"
    );
    assert!(
        matches!(mob.standing("peer"), Some(EntryStanding::Seated(_))),
        "the identity is an entry now"
    );
}

/// The retirement of an unlisted legacy member bound to no session is
/// pinned to the generation MobMachine decided on
/// (`MobHandle::retire_at_generation`): its own step retires the exact
/// incarnation it read, so an incarnation a respawn seated after the
/// verdict is never retired by it. The pin to the replaced generation is
/// refused, retryable, and retires nothing; the pin to the current one
/// retires the member.
///
/// RED (`RED-S2-pinned-retire.patch`): retire whatever incarnation the
/// identity holds (the plain retirement the session-less branch used
/// before): the respawned incarnation is retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retirement_pinned_to_a_generation_never_retires_a_respawned_incarnation() {
    let mob = ApplyMob::new("apply-pinned-retire").await;
    mob.handle
        .spawn_spec(worker_spec("pinned"))
        .await
        .expect("a member");
    let decided = mob.generation("pinned").await.expect("its generation");
    mob.handle
        .respawn(id("pinned"), None)
        .await
        .expect("a respawn seats its next incarnation");
    let respawned = mob.generation("pinned").await.expect("the next generation");
    assert_ne!(decided, respawned, "the respawn moved the incarnation");

    let refused = mob.handle.retire_at_generation(id("pinned"), decided).await;
    assert!(
        matches!(refused, Err(MobError::LifecycleOperationPending { .. })),
        "a pin to the replaced generation is refused, retryable: {refused:?}"
    );
    assert_eq!(
        mob.generation("pinned").await,
        Some(respawned),
        "the respawned incarnation is not retired"
    );

    mob.handle
        .retire_at_generation(id("pinned"), respawned)
        .await
        .expect("the pin to the current generation retires the member");
    mob.retirement_ended("pinned").await;
    assert!(!mob.is_member("pinned").await, "the member is retired");
}

/// An unlisted legacy member placed on a member host is never adopted: an
/// identity entry's member is local. MobMachine answers it
/// `RetireUnadopted`, and the complete roster retires it at its delivery
/// scope, captured at the incarnation MobMachine decided on, through its
/// member host, answered `Retired`. It was no entry, so its retirement
/// records no cause.
///
/// RED (`RED-P35-unadopted-kept.patch`): leave a member MobMachine answers
/// `RetireUnadopted` as it is: the roster answers it nothing, and it keeps
/// serving.
#[tokio::test(flavor = "multi_thread")]
async fn a_complete_roster_retires_an_unlisted_placed_legacy_member_through_its_host() {
    use super::placement_support as placement;
    let _guard = placement::REAL_COMMS_TEST_LOCK.lock().await;
    let scripted = placement::spawn_scripted_host_peer("apply-placed-legacy-host").await;
    let member = Arc::new(
        placement::spawn_peer_comms_endpoint("apply-placed-legacy-member", true, None).await,
    );
    scripted.script_member_identity("placed", placement::member_identity_of(&member));
    scripted.bind_member_endpoint("placed", Arc::clone(&member));
    let responder = placement::spawn_scripted_member_turn_responder(member);
    // The apply reads the members' binding history from the identity store
    // paired with the event store, which the fixture's custom composition
    // leaves out.
    let controlling = placement::create_controlling_mob_with_storage(
        "apply-placed-legacy",
        |events, mut storage, _custom| {
            let paired = InMemoryMobIdentityStore::paired_with_event_store(
                events,
                Arc::new(crate::store::SystemMobIdentityStoreClock),
            );
            let identity: Arc<dyn MobIdentityStore> = Arc::new(paired.clone());
            let identity_member: Arc<dyn crate::store::MobIdentityMemberStore> = Arc::new(paired);
            storage.identity = Arc::clone(&identity);
            storage.identity_member = Some(identity_member);
            (storage, identity)
        },
    )
    .await;
    let report = controlling.bind_scripted(&scripted).await;
    controlling
        .handle
        .spawn_spec(durably_marked(labelled(
            placement::placed_spawn_spec("worker", "placed", &report.host_id),
            "placed",
        )))
        .await
        .expect("a legacy host's placed member, marked and labelled");

    let outcome = tokio::time::timeout(
        STEP,
        controlling.handle.apply_declared_roster(empty_roster()),
    )
    .await
    .expect("the apply answers")
    .expect("the apply runs");
    assert!(
        matches!(
            outcome.unlisted.get(&id("placed")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{outcome:?}"
    );
    assert!(
        !controlling
            .handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity == id("placed")),
        "the placed member is retired"
    );
    let journal = controlling
        .storage_events
        .poll(0, usize::MAX)
        .await
        .expect("read the journal");
    assert_eq!(
        retirement_causes(&journal),
        vec![(id("placed"), None)],
        "one plain retirement: the member was no entry"
    );
    responder.shutdown();
    scripted.shutdown();
}

/// An unlisted legacy member whose retirement started already is neither
/// adopted nor retired again: MobMachine answers it not adoptable, and the
/// complete roster answers it `NotAdopted { reason: Retiring }`. Its own
/// retirement ends it, as a plain retirement: it was no entry, so the
/// retirement records no cause.
///
/// RED (`RED-P35-retiring-untyped.patch`): leave a member MobMachine
/// answers not adoptable unanswered (the shape before the typed outcome):
/// the roster answers it nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_roster_answers_a_retiring_unlisted_legacy_member_not_adopted() {
    let mob = ApplyMob::new("apply-unlisted-retiring").await;
    mob.handle
        .spawn_spec(durably_marked(identity_labelled("retiring", "retiring")))
        .await
        .expect("a legacy host's member, marked and labelled");
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("retiring"),
        "retire-runtime-quiesce",
    );
    let retiring = {
        let handle = mob.handle.clone();
        tokio::spawn(async move { handle.retire(id("retiring")).await })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the member's retirement starts");

    let outcome = mob.apply(empty_roster()).await;
    assert!(
        matches!(
            outcome.unlisted.get(&id("retiring")),
            Some(UnlistedEntryOutcome::NotAdopted {
                reason: NotAdoptedReason::Retiring
            })
        ),
        "{outcome:?}"
    );
    assert_eq!(mob.standing("retiring"), None, "it is no entry");

    hold.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement answers")
        .expect("the retirement task ends")
        .expect("the member is retired");
    mob.retirement_ended("retiring").await;
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("retiring"), None)],
        "one plain retirement, its own"
    );
}

/// Rollback of an unlisted retirement, in-process leg: a retirement start
/// row that records the cause `Unlisted`, read by a reader that predates
/// the cause (its decoder ignores the key), replays as a plain retirement.
/// A restart over the journal with the cause left out finishes the
/// retirement, the member leaves the roster, and the listed member is
/// served. The lane-run leg against the published Core is
/// `an_unlisted_retirement_start_row_is_read_by_097` below.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlisted_retirement_start_row_replays_as_a_plain_retirement_without_its_cause() {
    let mut mob = ApplyMob::new("apply-rollback-cause").await;
    mob.apply(DeclaredRoster::complete([
        declared("listed"),
        declared("unlisted"),
    ]))
    .await;
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unlisted"),
        "retire-runtime-quiesce",
    );
    let sealing = {
        let handle = mob.handle.clone();
        tokio::spawn(async move {
            handle
                .apply_declared_roster(DeclaredRoster::complete([declared("listed")]))
                .await
        })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the unlisted retirement starts");
    assert_eq!(
        retirement_causes(&mob.journal().await),
        vec![(id("unlisted"), Some(MemberRetirementCause::Unlisted))],
        "the start row records the cause"
    );

    let predating = predating_reader_journal(&mob.storage.events, None).await;
    let storage = MobStorage::with_events_and_runtime_metadata(
        predating,
        mob.storage.runtime_metadata.clone(),
    );
    mob.restart_into(storage, MobCompositionAuthority::Authoritative)
        .await;
    hold.release();
    let _ = tokio::time::timeout(STEP, sealing).await;

    mob.left("unlisted").await;
    assert_eq!(mob.standing("unlisted"), None);
    let member = mob
        .handle
        .list_members()
        .await
        .into_iter()
        .find(|member| member.agent_identity == id("listed"))
        .expect("the listed member is served");
    assert_eq!(member.status, MobMemberStatus::Active);
    mob.wake("listed").await;
}

/// A dropped apply never leaves the mob's applies refused. An opening whose
/// call is gone before the actor answers it is closed by the actor at once;
/// an apply dropped in its body is closed by the lease of its open fact. The
/// next apply opens either way.
///
/// RED: answer the opening with a bare verdict and arm the close guard in
/// the call once the answer arrives (the shape before this fix): the
/// opening whose call is gone leaves the open fact set, and the next apply
/// is refused `LifecycleOperationPending` for the life of the process.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_apply_never_refuses_the_next_one() {
    let mob = ApplyMob::new("apply-dropped").await;

    // An opening whose call is gone before the parked actor answers it.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let parked = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ParkActorForObservationTest {
            entered_tx,
            release_rx,
            reply_tx,
        })
        .await
        .expect("enqueue the parking command");
    entered_rx.await.expect("the actor parks");
    let opening = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::OpenDeclaredApply { reply_tx })
        .await
        .expect("enqueue an opening behind the parked actor");
    drop(opening);
    let _ = release_tx.send(());
    let _ = parked.await;
    let opened = mob
        .apply(DeclaredRoster::partial([declared("after-dropped-opening")]))
        .await;
    assert!(
        matches!(
            answer(&opened, "after-dropped-opening"),
            DeclaredEntryOutcome::Seated { .. }
        ),
        "{opened:?}"
    );

    // An apply dropped in its body: it waits on the role read of an unseated
    // identity's archived session.
    mob.apply(DeclaredRoster::partial([declared("revived")]))
        .await;
    mob.wake("revived").await;
    tokio::time::timeout(STEP, mob.handle.retire(id("revived")))
        .await
        .expect("the retire answers")
        .expect("the retire succeeds");
    assert!(
        mob.archived_record("revived").is_some(),
        "the retirement archived the session"
    );
    let reads = mob.service.persisted_session_metadata_load_call_count();
    mob.service
        .set_persisted_session_metadata_delay_ms(3_600_000);
    let reading = tokio::spawn({
        let handle = mob.handle.clone();
        async move {
            handle
                .apply_declared_roster(DeclaredRoster::partial([declared("revived")]))
                .await
        }
    });
    let deadline = tokio::time::Instant::now() + STEP;
    while mob.service.persisted_session_metadata_load_call_count() == reads {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the apply never reached its role read"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    reading.abort();
    let _ = reading.await;
    mob.service.set_persisted_session_metadata_delay_ms(0);
    let opened = mob
        .apply(DeclaredRoster::partial([declared("after-dropped-body")]))
        .await;
    assert!(
        matches!(
            answer(&opened, "after-dropped-body"),
            DeclaredEntryOutcome::Seated { .. }
        ),
        "{opened:?}"
    );
}

/// Seat `name`, wake it and retire it, so its session is archived and its
/// next declaration reads the role that session was built under.
async fn archived_identity(mob: &ApplyMob, name: &str) {
    mob.apply(DeclaredRoster::partial([declared(name)])).await;
    mob.wake(name).await;
    tokio::time::timeout(STEP, mob.handle.retire(id(name)))
        .await
        .expect("the retire answers")
        .expect("the retire succeeds");
    assert!(
        mob.archived_record(name).is_some(),
        "the retirement archived the session"
    );
}

/// An apply of `name` that has reached its role read, which the mock holds.
async fn apply_held_at_its_role_read(
    mob: &ApplyMob,
    handle: MobHandle,
    name: &str,
) -> tokio::task::JoinHandle<Result<DeclaredRosterOutcome, MobError>> {
    let reads = mob.service.persisted_session_metadata_load_call_count();
    mob.service.hold_persisted_session_metadata_reads();
    let roster = DeclaredRoster::partial([declared(name)]);
    let applying = tokio::spawn(async move { handle.apply_declared_roster(roster).await });
    let deadline = tokio::time::Instant::now() + STEP;
    while mob.service.persisted_session_metadata_load_call_count() == reads {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the apply never reached its role read"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    applying
}

/// The close of an apply whose caller's grant ends while it runs closes its
/// open fact: the close is the lease's own command on the internal lane, so
/// no grant refuses it, and the owner's next apply opens.
///
/// RED: send the close under the opening call's authority, with the
/// `Retire` scope (the shape before this fix): the revoked principal's close
/// is refused `ScopeDenied`, the open fact stays set, and the owner's next
/// apply is refused `LifecycleOperationPending` until the process restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_after_a_revoked_grant_never_refuses_the_next_apply() {
    use crate::control_policy::{CommandAuthority, MobControlPrincipal};
    use crate::machines::mob_machine::ControlScope;

    let mob = ApplyMob::new("apply-close-revoked").await;
    archived_identity(&mob, "revived").await;
    let principal =
        meerkat_core::auth::PrincipalId::new("declared-applier").expect("a principal id");
    tokio::time::timeout(
        STEP,
        mob.handle.grant_scopes(
            MobControlPrincipal::Owner,
            principal.clone(),
            [ControlScope::Retire, ControlScope::SendCommand]
                .into_iter()
                .collect(),
            None,
        ),
    )
    .await
    .expect("the grant answers")
    .expect("the owner grants the principal");
    let applier = mob
        .handle
        .clone()
        .with_command_authority(CommandAuthority::principal(MobControlPrincipal::External(
            principal.clone(),
        )));

    let applying = apply_held_at_its_role_read(&mob, applier, "revived").await;
    tokio::time::timeout(
        STEP,
        mob.handle
            .revoke_scopes(MobControlPrincipal::Owner, principal, None),
    )
    .await
    .expect("the revoke answers")
    .expect("the owner revokes the principal's grant");
    mob.service.release_persisted_session_metadata_reads();
    let _ = tokio::time::timeout(STEP, applying)
        .await
        .expect("the principal's apply ends")
        .expect("the apply task joins");

    let opened = mob
        .apply(DeclaredRoster::partial([declared("after-revoked-grant")]))
        .await;
    assert!(
        matches!(
            answer(&opened, "after-revoked-grant"),
            DeclaredEntryOutcome::Seated { .. }
        ),
        "{opened:?}"
    );
}

/// The close of an apply that reaches the actor while a Shutdown step joins
/// its work closes its open fact once that Shutdown fails and the actor goes
/// on serving: the step retains it as the actor's own completion, never
/// refuses it, and the next apply opens.
///
/// RED: answer the close as a caller request in a Shutdown step (the shape
/// before this fix): the step refuses it `ShutdownInProgress`, the open fact
/// stays set after the failed Shutdown, and the next apply is refused
/// `LifecycleOperationPending` until the process restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_during_a_failed_shutdown_never_refuses_the_next_apply() {
    let mob = ApplyMob::new("apply-close-shutdown").await;
    archived_identity(&mob, "revived").await;
    let applying = apply_held_at_its_role_read(&mob, mob.handle.clone(), "revived").await;

    // A Shutdown whose drain joins a held task, and then fails.
    let release_drain = tokio::time::timeout(STEP, mob.handle.hold_shutdown_drain_for_test())
        .await
        .expect("the held task is spawned")
        .expect("spawn the held task");
    crate::runtime::actor::fail_next_shutdown_drain_for_test(mob.handle.mob_id());
    let mut admitted = mob
        .handle
        .lifecycle_observations
        .shutdown_admitted
        .subscribe();
    let shutdown = tokio::spawn({
        let handle = mob.handle.clone();
        async move { handle.shutdown().await }
    });
    tokio::time::timeout(STEP, admitted.wait_for(|admitted| *admitted))
        .await
        .expect("the Shutdown is admitted")
        .expect("the observation outlives the row");

    // The apply's call is dropped while the Shutdown drains: its lease sends
    // the close then.
    applying.abort();
    let _ = applying.await;
    mob.service.release_persisted_session_metadata_reads();
    drop(release_drain);
    tokio::time::timeout(STEP, shutdown)
        .await
        .expect("the Shutdown returns")
        .expect("the Shutdown task joins")
        .expect_err("the Shutdown fails in its drain");

    let opened = tokio::time::timeout(
        STEP,
        mob.handle
            .apply_declared_roster(DeclaredRoster::partial(std::iter::empty::<DeclaredEntry>())),
    )
    .await
    .expect("the next apply answers");
    assert!(
        opened.is_ok(),
        "the next apply opens after the failed Shutdown: {opened:?}"
    );
}

/// Rollback of an unlisted retirement, lane-run leg: needs the published
/// Core 0.9.7 (`meerkat-mob` 0.9.7).
///
/// This build writes the fixture: a persistent mob store (SQLite) at
/// `$MEERKAT_ROLLBACK_FIXTURE_DIR/unlisted-retirement/mob.sqlite` holding
/// two identities the declared apply seated, and a complete apply that
/// unlisted one, interrupted after its retirement's durable start: the
/// start row carries the cause `unlisted`, and no terminal follows. The
/// lane resumes it with Core 0.9.7, whose event decoder ignores a key it
/// does not know (it rejects no unknown field), and checks: the resume
/// succeeds, the unlisted member's retirement is finished as a plain one,
/// and the listed member is listed `active` and woken by a delivery.
///
/// RED: a cause the 0.9.7 decoder cannot ignore (a stored key on a public
/// field, or a new event kind) fails the 0.9.7 resume of this fixture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "lane:rollback - writes the fixture the published Core 0.9.7 resumes"]
async fn an_unlisted_retirement_start_row_is_read_by_097() {
    let dir = rollback_fixture_dir("unlisted-retirement");
    let handle = open_apply_fixture(&dir, "rollback-unlisted-retirement").await;
    handle
        .apply_declared_roster(DeclaredRoster::complete([
            declared("listed"),
            declared("unlisted"),
        ]))
        .await
        .expect("the apply runs");
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unlisted"),
        "retire-runtime-quiesce",
    );
    let sealing = {
        let handle = handle.clone();
        tokio::spawn(async move {
            handle
                .apply_declared_roster(DeclaredRoster::complete([declared("listed")]))
                .await
        })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the unlisted retirement starts");
    crash_stop_and_release_routes(handle).await;
    hold.release();
    let _ = tokio::time::timeout(STEP, sealing).await;
}

/// Rollback of the declared apply's rows, in-process leg: they are plain
/// member rows. The apply writes no new event kind and no identity intent
/// row: its seats are `MemberSpawned` rows and its unlisted retirement a
/// `MemberRetirementStarted` and a `MemberRetired` row, whose internal
/// fields (the entry, the cause, the history notice) a predating reader
/// ignores. Read so, the members are served as ordinary members: listed
/// active and woken by a delivery. The lane-run leg against the published
/// Core is `declared_apply_rows_are_served_by_097` below; the leg of Meta
/// 0.9.6's roster pass over them belongs with the Meta change that moves
/// the roster pass onto the declared apply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declared_apply_rows_are_plain_members_to_096() {
    let mut mob = ApplyMob::new("apply-rollback-plain").await;
    let mut written = Vec::new();
    let before = mob.journal().await.len();
    mob.apply(DeclaredRoster::complete([
        declared("plain-a"),
        declared("plain-b"),
        declared("unlisted"),
    ]))
    .await;
    written.extend(mob.journal().await.into_iter().skip(before));
    mob.wake("plain-a").await;
    let before = mob.journal().await.len();
    let sealed = mob
        .apply(DeclaredRoster::complete([
            declared("plain-a"),
            declared("plain-b"),
        ]))
        .await;
    assert!(
        matches!(
            sealed.unlisted.get(&id("unlisted")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{sealed:?}"
    );
    written.extend(mob.journal().await.into_iter().skip(before));
    let kinds: BTreeSet<String> = written
        .iter()
        .map(|event| {
            serde_json::to_value(&event.kind).expect("encode the event kind")["type"]
                .as_str()
                .expect("a tagged event kind")
                .to_string()
        })
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from([
            "member_retired".to_string(),
            "member_retirement_started".to_string(),
            "member_spawned".to_string(),
        ]),
        "the apply writes plain member rows only"
    );
    for name in ["plain-a", "plain-b"] {
        assert_eq!(
            mob.handle
                .identity_management(&id(name))
                .await
                .expect("the identity store answers"),
            MemberIdentityManagement::CommandDriven,
            "{name} has no identity intent row"
        );
    }

    let predating = predating_reader_journal(&mob.storage.events, None).await;
    let storage = MobStorage::with_events_and_runtime_metadata(
        predating,
        mob.storage.runtime_metadata.clone(),
    );
    mob.restart_into(storage, MobCompositionAuthority::Authoritative)
        .await;
    let members = mob.handle.list_members().await;
    for name in ["plain-a", "plain-b"] {
        let member = members
            .iter()
            .find(|member| member.agent_identity == id(name))
            .unwrap_or_else(|| panic!("{name} is listed"));
        assert_eq!(member.status, MobMemberStatus::Active, "{name}");
        assert_eq!(
            mob.standing(name),
            None,
            "{name} reads as an ordinary member"
        );
    }
    assert!(!mob.is_member("unlisted").await);
    mob.wake("plain-b").await;
}

/// Rollback of the declared apply's rows, lane-run leg: needs the
/// published Core 0.9.7 (`meerkat-mob` 0.9.7).
///
/// This build writes the fixture: a persistent mob store (SQLite) at
/// `$MEERKAT_ROLLBACK_FIXTURE_DIR/declared-apply/mob.sqlite` holding three
/// identities the declared apply seated and the complete apply that
/// unlisted one, retired. The lane resumes it with Core 0.9.7 and checks:
/// the two listed members are listed `active` and woken by a delivery, and
/// the unlisted one is no member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "lane:rollback - writes the fixture the published Core 0.9.7 resumes"]
async fn declared_apply_rows_are_served_by_097() {
    let dir = rollback_fixture_dir("declared-apply");
    write_rollback_fixture(&dir, "rollback-declared-apply", |handle| async move {
        handle
            .apply_declared_roster(DeclaredRoster::complete([
                declared("plain-a"),
                declared("plain-b"),
                declared("unlisted"),
            ]))
            .await
            .expect("the apply runs");
        let sealed = handle
            .apply_declared_roster(DeclaredRoster::complete([
                declared("plain-a"),
                declared("plain-b"),
            ]))
            .await
            .expect("the apply runs");
        assert!(
            matches!(
                sealed.unlisted.get(&id("unlisted")),
                Some(UnlistedEntryOutcome::Retired)
            ),
            "{sealed:?}"
        );
    })
    .await;
}

/// Rollback of Meta's roster pass onto the declared apply, Core leg (the
/// support window is the previous matched release). The previous Meta
/// release seats an identity Core holds no member for with a dormant seat
/// that carries no entry custody. Over an identity entry that a retirement
/// outside a seal left unseated, that seat is refused typed
/// (`IdentityMember`) and writes nothing: the entry stays the identity's,
/// unseated, every pass is refused the same way with nothing moved, and no
/// second member takes the identity's name. The upgrade guide's step for a
/// rollback wakes such identities first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previous_meta_seat_of_an_unseated_entry_is_refused_typed_and_writes_nothing() {
    let mob = ApplyMob::new("apply-rollback-unseated").await;
    let outcome = mob
        .apply(DeclaredRoster::complete([declared("unseated")]))
        .await;
    assert!(
        matches!(seated_on(&outcome, "unseated"), Some((_, None))),
        "{outcome:?}"
    );
    mob.handle
        .retire(id("unseated"))
        .await
        .expect("a retirement outside a seal");
    mob.retirement_ended("unseated").await;
    assert!(
        matches!(mob.standing("unseated"), Some(EntryStanding::Unseated(_))),
        "the retirement leaves the entry unseated"
    );
    let journal = mob.journal().await.len();

    for pass in 0..2 {
        let outcomes = mob
            .handle
            .seat_dormant_members(vec![worker_spec("unseated")])
            .await
            .expect("the seat batch answers");
        assert!(
            matches!(
                outcomes.as_slice(),
                [DormantSeatOutcome::Refused {
                    error: MobError::IdentityMember { member_id },
                    ..
                }] if *member_id == id("unseated")
            ),
            "pass {pass}: {outcomes:?}"
        );
    }
    assert_eq!(mob.journal().await.len(), journal, "no refusal wrote a row");
    assert!(
        !mob.is_member("unseated").await,
        "no member takes the identity's name"
    );
    assert!(
        matches!(mob.standing("unseated"), Some(EntryStanding::Unseated(_))),
        "the entry stays the identity's, unseated"
    );
}

fn rollback_fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(
        std::env::var_os("MEERKAT_ROLLBACK_FIXTURE_DIR")
            .expect("MEERKAT_ROLLBACK_FIXTURE_DIR names the fixture directory"),
    )
    .join(name);
    std::fs::create_dir_all(&dir).expect("create the fixture directory");
    dir
}

/// Create the fixture mob `mob_id` on a persistent store in `dir`: what the
/// published binaries resume.
async fn open_apply_fixture(dir: &std::path::Path, mob_id: &str) -> MobHandle {
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let mut definition = sample_definition();
    definition.id = MobId::from(mob_id);
    MobBuilder::new(
        definition,
        MobStorage::persistent(dir.join("mob.sqlite")).expect("open the fixture store"),
    )
    .with_session_service(service)
    .with_member_comms_identity_root(dir.join("comms-keys"))
    .create()
    .await
    .expect("create the fixture mob")
}

/// A host's build preparer that asks to retry every preparation and records
/// the identity of each.
#[derive(Default)]
struct RetryingPreparer {
    asked: Mutex<Vec<AgentIdentity>>,
}

impl RetryingPreparer {
    fn asked(&self) -> Vec<AgentIdentity> {
        self.asked.lock().expect("preparations").clone()
    }
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for RetryingPreparer {
    async fn prepare_member_build(
        &self,
        request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        self.asked
            .lock()
            .expect("preparations")
            .push(request.agent_identity.clone());
        Err(crate::runtime::MemberBuildPreparationRefusal::Retryable {
            reason: "the host is not ready for this member yet".to_string(),
        })
    }
}

/// A build preparation the host asked to retry and a first-boot preparation
/// the host owes are told apart by MobMachine, and typed apart to the host.
/// The first-boot identity's wakes are refused `HostPreparationPending` and
/// never ask the host's build preparer; a seated member whose preparer asked
/// to retry is recorded owing `BuildPreparationRetry`, and its wakes are
/// refused `BuildPreparationRetry` without asking the preparer again. On the
/// wire both are `host_preparation_pending`.
///
/// RED before MobMachine recorded the retry: the retried member owed nothing
/// MobMachine knew of, its refusal was `HostPreparationPending`, and its
/// next wake asked the preparer again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retryable_build_preparation_and_a_first_boot_request_are_told_apart_by_core() {
    let preparer = Arc::new(RetryingPreparer::default());
    let mut mob = ApplyMob::with_preparer(
        "apply-preparations-told-apart",
        preparer.clone(),
        Duration::from_mins(10),
    )
    .await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("imported"),
            declared("retried"),
        ]))
        .await;
    for name in ["imported", "retried"] {
        assert!(seated_on(&seated, name).is_some(), "{name}: {seated:?}");
    }
    mob.restart_host_pending(&["imported"]).await;
    assert_eq!(
        mob.preparation_owed("imported"),
        Some(dsl::HostPreparationCause::FirstBootRow),
        "the host owes the first-boot preparation of imported"
    );
    assert_eq!(mob.preparation_owed("retried"), None);

    mob.wake_refused_for_host_preparation("imported").await;
    assert!(
        preparer.asked().is_empty(),
        "a wake refused for a first-boot preparation never asks the build preparer"
    );

    for attempt in 1..=2 {
        let refused = tokio::time::timeout(STEP, mob.handle.ensure_member_live(&id("retried")))
            .await
            .expect("the wake answers");
        assert!(
            refused_for_build_preparation_retry(&refused),
            "wake {attempt} of retried is refused for the retry: {refused:?}"
        );
        assert_eq!(
            mob.preparation_owed("retried"),
            Some(dsl::HostPreparationCause::BuildPreparationRetry),
            "wake {attempt}: MobMachine records the build preparation the host asked to retry"
        );
        assert_eq!(
            preparer.asked(),
            vec![id("retried")],
            "wake {attempt}: the build preparer is asked once, by the first wake"
        );
    }
    assert_eq!(
        mob.preparation_owed("imported"),
        Some(dsl::HostPreparationCause::FirstBootRow),
        "the first-boot preparation is unchanged"
    );
    mob.wake_refused_for_host_preparation("imported").await;
}

/// A hook that records what the read handle it is given answers for the
/// mob's composition authority, before any member can run.
fn recording_authority_hook() -> (
    crate::MobBeforeActivation,
    Arc<std::sync::Mutex<Vec<MobCompositionAuthority>>>,
) {
    let seen: Arc<std::sync::Mutex<Vec<MobCompositionAuthority>>> = Arc::default();
    let recorded = seen.clone();
    let hook: crate::MobBeforeActivation = Arc::new(move |read: crate::MobReadHandle| {
        let recorded = recorded.clone();
        Box::pin(async move {
            let authority = read.composition_authority()?;
            recorded.lock().expect("seen").push(authority);
            Ok(())
        })
    });
    (hook, seen)
}

/// What a host's own handle reads of the mob's composition authority.
fn authority_read_by(handle: &MobHandle) -> MobCompositionAuthority {
    handle
        .composition_authority()
        .expect("the host's handle reads the machine's state")
}

/// What the read handle of a host's own handle reads of it.
fn authority_read_through(handle: &MobHandle) -> MobCompositionAuthority {
    handle
        .read_handle()
        .composition_authority()
        .expect("the host's read handle reads the machine's state")
}

/// A handle answers the composition authority its mob's machine holds from
/// the first moment a host can hold one. The value is seeded into the
/// machine before any handle exists, on a create and on a resume, so the
/// read handle given to the pre-activation hook already answers it, and
/// the handle the start returns answers the same. A mob resumed as a
/// candidate never reads as authoritative, not even inside its hook, and
/// one resumed authoritative again reads so.
#[tokio::test]
async fn a_handle_answers_the_composition_authority_from_the_first_moment_a_host_holds_one() {
    let keys = tempfile::tempdir().expect("a comms identity root");
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let storage = MobStorage::in_memory();

    // Created: no authority stated, so the mob is authoritative.
    let (hook, seen) = recording_authority_hook();
    let created = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "authority-read"),
        storage.clone(),
    )
    .with_session_service(service.clone())
    .with_member_comms_identity_root(keys.path())
    .before_activation(hook)
    .create()
    .await
    .expect("create the mob");
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![MobCompositionAuthority::Authoritative],
        "the hook of a create reads the authority once"
    );
    assert_eq!(
        authority_read_by(&created),
        MobCompositionAuthority::Authoritative
    );
    assert_eq!(
        authority_read_through(&created),
        MobCompositionAuthority::Authoritative
    );

    // Resumed as a candidate, then authoritative again: each start's hook
    // and each returned handle answer what that start was built with.
    let mut handle = created;
    let mut service = service;
    for authority in [
        MobCompositionAuthority::NonAuthoritative,
        MobCompositionAuthority::Authoritative,
    ] {
        let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
        let _ = restarted.enable_runtime_adapter();
        crash_stop_and_release_routes(handle.clone()).await;
        service = restarted;
        let (hook, seen) = recording_authority_hook();
        let builder = MobBuilder::for_resume(storage.clone())
            .with_session_service(service.clone())
            .with_member_comms_identity_root(keys.path())
            .with_composition_authority(authority)
            .before_activation(hook)
            .notify_orchestrator_on_resume(false);
        handle = tokio::time::timeout(STEP, Box::pin(builder.resume()))
            .await
            .expect("the restart answers")
            .expect("the restart succeeds");
        assert_eq!(
            *seen.lock().expect("seen"),
            vec![authority],
            "the hook of a resume reads the authority the start was built with"
        );
        assert_eq!(authority_read_by(&handle), authority);
        assert_eq!(authority_read_through(&handle), authority);
    }
}

/// A create's handle shows what the build seeded into the mob's machine
/// from the first moment a host can hold one: inside its pre-activation
/// hook. The machine's own first value of the composition authority is
/// "authoritative", so on an authoritative create that value alone cannot
/// show whether the builder seeded the machine before it made the handle's
/// view of it. The same seed carries the identities whose first-boot
/// preparation the host owes, and the machine holds none of its own: an
/// identity the build named reads as owing that preparation inside the
/// hook, and one it did not name reads as owing none. A view made before
/// the seed, or a seed that never ran, reads no preparation owed here.
#[tokio::test]
async fn an_authoritative_create_reads_what_its_build_seeded_inside_its_hook() {
    // What one run of the hook read: the authority, the preparation owed by
    // the identity the build named, and by one it did not name.
    type Seen = (
        MobCompositionAuthority,
        Option<dsl::HostPreparationCause>,
        Option<dsl::HostPreparationCause>,
    );
    let keys = tempfile::tempdir().expect("a comms identity root");
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let seen: Arc<std::sync::Mutex<Vec<Seen>>> = Arc::default();
    let recorded = seen.clone();
    let hook: crate::MobBeforeActivation = Arc::new(move |read: crate::MobReadHandle| {
        let recorded = recorded.clone();
        Box::pin(async move {
            let read_in_the_hook = (
                read.composition_authority()?,
                read.host_preparation_owed_for_test(&id("imported"))?,
                read.host_preparation_owed_for_test(&id("unnamed"))?,
            );
            recorded.lock().expect("seen").push(read_in_the_hook);
            Ok(())
        })
    });
    let created = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "authority-seed-order"),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .with_member_comms_identity_root(keys.path())
    .with_host_pending_members([id("imported")])
    .before_activation(hook)
    .create()
    .await
    .expect("create the mob");
    assert_eq!(
        *seen.lock().expect("seen"),
        vec![(
            MobCompositionAuthority::Authoritative,
            Some(dsl::HostPreparationCause::FirstBootRow),
            None,
        )],
        "the hook of an authoritative create reads the seed once: the authority, the \
         preparation the build named owed and none for an identity it did not name"
    );
    assert_eq!(
        authority_read_by(&created),
        MobCompositionAuthority::Authoritative,
        "the handle the create returns"
    );
    assert_eq!(
        created
            .read_handle()
            .host_preparation_owed_for_test(&id("imported"))
            .expect("the host's read handle reads the machine's state"),
        Some(dsl::HostPreparationCause::FirstBootRow),
        "its read handle reads the same preparation owed"
    );
}

/// Nothing changes the composition authority after the launch seeded it:
/// the read made once the start has returned, the read made while the mob
/// is stopped and the read made after its stop was lifted answer what the
/// launch was built with, on an authoritative mob.
#[tokio::test]
async fn the_composition_authority_reads_as_seeded_after_the_start_and_after_a_stop_and_a_lift() {
    let authority = MobCompositionAuthority::Authoritative;
    let keys = tempfile::tempdir().expect("a comms identity root");
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "authority-after-stop"),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .with_member_comms_identity_root(keys.path())
    .with_composition_authority(authority)
    .create()
    .await
    .expect("create the mob");
    assert_eq!(
        authority_read_by(&handle),
        authority,
        "once the start has returned"
    );
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");
    assert_eq!(authority_read_by(&handle), authority, "while stopped");
    tokio::time::timeout(STEP, handle.resume())
        .await
        .expect("the lift answers")
        .expect("the stop is lifted");
    assert_eq!(
        authority_read_by(&handle),
        authority,
        "after the stop was lifted"
    );
    assert_eq!(authority_read_through(&handle), authority);
}

/// The composition authority is a fact of the machine's state, and its
/// read stands on the right every such read stands on: a handle whose
/// principal does not hold the List scope is refused `ScopeDenied` naming
/// that scope and learns nothing, and the host's own handle reads it.
///
/// RED before the read took the right: it answered every handle.
#[tokio::test]
async fn the_composition_authority_is_read_only_with_the_list_scope() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let on_the_agent_lane = handle
        .clone()
        .with_command_authority(crate::control_policy::CommandAuthority::agent_lane());
    let denied = on_the_agent_lane.composition_authority();
    assert!(
        matches!(
            &denied,
            Err(MobError::ScopeDenied(denial)) if denial.required == crate::ControlScope::List
        ),
        "a handle without the List scope is refused: {denied:?}"
    );
    let denied = on_the_agent_lane.read_handle().composition_authority();
    assert!(
        matches!(
            &denied,
            Err(MobError::ScopeDenied(denial)) if denial.required == crate::ControlScope::List
        ),
        "and so is its read handle: {denied:?}"
    );
    assert_eq!(
        authority_read_by(&handle),
        MobCompositionAuthority::Authoritative,
        "the host's own handle reads it as before"
    );
    assert_eq!(
        authority_read_through(&handle),
        MobCompositionAuthority::Authoritative
    );
}

// ---------------------------------------------------------------------------
// The roster preview ([`MobHandle::preview_declared_roster`])
// ---------------------------------------------------------------------------

/// `name`'s preview in `preview`.
fn previewed<'a>(preview: &'a DeclaredRosterPreview, name: &str) -> &'a DeclaredEntryPreview {
    preview
        .entries
        .get(&id(name))
        .unwrap_or_else(|| panic!("{name} is previewed: {preview:?}"))
}

/// The verdict `name` is previewed with, when its preview is a verdict.
fn previewed_verdict(preview: &DeclaredRosterPreview, name: &str) -> Option<DeclaredEntryVerdict> {
    match previewed(preview, name) {
        DeclaredEntryPreview::Verdict(verdict) => Some(*verdict),
        _ => None,
    }
}

impl ApplyMob {
    /// Preview `roster`; the read itself answers.
    async fn preview(&self, roster: DeclaredRoster) -> DeclaredRosterPreview {
        tokio::time::timeout(STEP, self.handle.preview_declared_roster(roster))
            .await
            .expect("the preview answers")
            .expect("the preview reads")
    }

    /// Stop the mob.
    async fn stop(&self) {
        tokio::time::timeout(STEP, self.handle.stop())
            .await
            .expect("the stop answers")
            .expect("the mob stops");
    }

    /// Lift the mob's stop.
    async fn lift(&self) {
        tokio::time::timeout(STEP, self.handle.resume())
            .await
            .expect("the lift answers")
            .expect("the stop is lifted");
    }

    /// The mob's lifecycle phase.
    async fn phase(&self) -> MobState {
        self.handle.status().await.expect("the mob's phase reads")
    }
}

/// A roster preview answers, for each identity the roster declares, the
/// verdict the roster's apply gets, and changes nothing. Over a running mob
/// it is decided on the mob's state as it is. Over a stopped mob it is
/// decided as after the mob's resume, and the mob stays stopped: here the
/// same four verdicts, a kept seat, a role migration the roster declares, a
/// role move it does not declare (held) and an identity owed its seat. The
/// preview writes no journal row, the machine state the actor publishes is
/// the same before and after it, no identity is declared and no member
/// leaves Dormant. The apply made once the stop is lifted answers what the
/// preview said.
///
/// RED: the code before the read existed does not compile this row. Decide a
/// stopped mob's preview without the copy's resume (drop the `Resume` from
/// `preview_declared_entries`): MobMachine answers every declaration
/// `MobNotRunning`, and the stopped preview reads no verdict.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_answers_the_verdicts_of_the_apply_and_writes_nothing() {
    let mob = ApplyMob::new("preview-verdicts").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("kept"),
            declared("moved"),
            declared("held"),
        ]))
        .await;
    for name in ["kept", "moved", "held"] {
        assert!(seated_on(&seated, name).is_some(), "{name}: {seated:?}");
    }
    // The member the roster migrates has run: its session is one a build
    // created, which the migration's restamp keeps.
    mob.wake("moved").await;
    let roster = || {
        DeclaredRoster::complete([
            declared("kept"),
            declared_as("moved", "lead", crate::MobRuntimeMode::TurnDriven),
            declared_as("held", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("new"),
        ])
        .with_role_migration("moved", "worker")
    };
    let expected = [
        ("kept", DeclaredEntryVerdict::Kept),
        ("moved", DeclaredEntryVerdict::RoleMigrate),
        ("held", DeclaredEntryVerdict::RoleMigrationHeld),
        ("new", DeclaredEntryVerdict::SeatOwed),
    ];

    // Running: decided over the state as it is.
    let journal = mob.journal().await.len();
    let state = mob.handle.machine_state_watch_rx.borrow().clone();
    let running = mob.preview(roster()).await;
    assert!(
        !running.decided_as_resumed,
        "a running mob is previewed as it is: {running:?}"
    );
    for (name, verdict) in expected {
        assert_eq!(
            previewed_verdict(&running, name),
            Some(verdict),
            "{name} over the running mob: {running:?}"
        );
    }
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a preview writes no row"
    );
    assert!(
        *mob.handle.machine_state_watch_rx.borrow() == state,
        "a preview changes no machine state"
    );

    // Stopped: decided as after the resume, and the mob stays stopped.
    mob.stop().await;
    let journal = mob.journal().await.len();
    let state = mob.handle.machine_state_watch_rx.borrow().clone();
    let stopped = mob.preview(roster()).await;
    assert!(
        stopped.decided_as_resumed,
        "a stopped mob is previewed as after its resume: {stopped:?}"
    );
    for (name, verdict) in expected {
        assert_eq!(
            previewed_verdict(&stopped, name),
            Some(verdict),
            "{name} over the stopped mob: {stopped:?}"
        );
    }
    assert!(
        stopped.resumes.is_empty(),
        "a member that holds its seat and an identity that never existed resume no session: \
         {stopped:?}"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a preview of a stopped mob writes no row"
    );
    assert!(
        *mob.handle.machine_state_watch_rx.borrow() == state,
        "a preview of a stopped mob changes no machine state"
    );
    assert_eq!(
        mob.phase().await,
        MobState::Stopped,
        "the mob stays stopped"
    );
    assert_eq!(mob.standing("new"), None, "a preview declares nothing");
    for name in ["kept", "moved", "held"] {
        assert_eq!(
            mob.role(name).await,
            Some(ProfileName::from("worker")),
            "{name}: a preview moves no member"
        );
    }
    assert_eq!(
        mob.materialization("kept"),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "a preview wakes no member"
    );

    // The apply, once the stop is lifted, answers what the preview said.
    mob.lift().await;
    let applied = mob.apply_settled(roster(), "moved").await;
    assert!(
        matches!(answer(&applied, "kept"), DeclaredEntryOutcome::Kept),
        "{applied:?}"
    );
    assert!(
        matches!(
            answer(&applied, "moved"),
            DeclaredEntryOutcome::RoleMigrated { .. }
        ),
        "{applied:?}"
    );
    assert!(
        matches!(
            answer(&applied, "held"),
            DeclaredEntryOutcome::RoleMigrationHeld { from, to }
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{applied:?}"
    );
    assert!(seated_on(&applied, "new").is_some(), "{applied:?}");
}

/// A candidate composition over a stopped mob reads, from the preview, the
/// verdict the authoritative composition's apply gives each identity once it
/// has lifted the mob. Its own apply answers nothing of the roster there: a
/// stopped mob opens no apply, and a candidate lifts no stopped mob. The
/// preview writes nothing, lifts nothing and names only the identities the
/// roster declares. The authoritative composition that then lifts the mob
/// and applies the roster answers what the candidate's preview said, and
/// unlists the identity the roster left out.
///
/// RED: the code before the read existed does not compile this row; its
/// apply over the stopped mob is the invalid transition the row shows first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_previews_a_stopped_mob_as_the_authoritative_apply_decides_it() {
    let mut mob = ApplyMob::new("preview-candidate-stopped").await;
    let seated = mob
        .apply(DeclaredRoster::complete([
            declared("listed"),
            declared("moved"),
            declared("left-out"),
        ]))
        .await;
    for name in ["listed", "moved", "left-out"] {
        assert!(seated_on(&seated, name).is_some(), "{name}: {seated:?}");
    }
    mob.stop().await;
    mob.restart_as(MobCompositionAuthority::NonAuthoritative)
        .await;
    assert_eq!(
        mob.phase().await,
        MobState::Stopped,
        "the candidate resumes the store as stopped as it was left"
    );
    let journal = mob.journal().await.len();
    let roster = || {
        DeclaredRoster::complete([
            declared("listed"),
            declared_as("moved", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("new"),
        ])
    };

    let refused = tokio::time::timeout(STEP, mob.handle.apply_declared_roster(roster()))
        .await
        .expect("the apply answers");
    assert!(
        matches!(refused, Err(MobError::InvalidTransition { .. })),
        "a stopped mob opens no apply: {refused:?}"
    );

    let preview = mob.preview(roster()).await;
    assert!(preview.decided_as_resumed, "{preview:?}");
    for (name, verdict) in [
        ("listed", DeclaredEntryVerdict::Kept),
        ("moved", DeclaredEntryVerdict::RoleMigrationHeld),
        ("new", DeclaredEntryVerdict::SeatOwed),
    ] {
        assert_eq!(
            previewed_verdict(&preview, name),
            Some(verdict),
            "{name}: {preview:?}"
        );
    }
    assert!(
        !preview.entries.contains_key(&id("left-out")),
        "the preview answers the identities the roster declares: {preview:?}"
    );
    assert_eq!(
        mob.journal().await.len(),
        journal,
        "a candidate's preview writes no row"
    );
    assert_eq!(
        mob.phase().await,
        MobState::Stopped,
        "a candidate's preview lifts nothing"
    );
    assert!(mob.is_member("left-out").await);
    assert_eq!(mob.standing("new"), None);

    mob.restart().await;
    assert_eq!(mob.phase().await, MobState::Stopped);
    mob.lift().await;
    let applied = mob.apply_settled(roster(), "moved").await;
    assert!(
        matches!(answer(&applied, "listed"), DeclaredEntryOutcome::Kept),
        "{applied:?}"
    );
    assert!(
        matches!(
            answer(&applied, "moved"),
            DeclaredEntryOutcome::RoleMigrationHeld { from, to }
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{applied:?}"
    );
    assert!(seated_on(&applied, "new").is_some(), "{applied:?}");
    assert!(
        matches!(
            applied.unlisted.get(&id("left-out")),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{applied:?}"
    );
}

/// A listed legacy member (a member a host seated under its identity before
/// identity entries existed) is previewed on the basis the apply's adoption
/// of it gives, by an authoritative composition and by a candidate alike,
/// over a stopped mob: a member with both marks is kept, one the roster
/// moves to another role with no migration declared is held, and a raw
/// member with no mark keeps the name a worker's. The preview adopts
/// nothing: no member becomes an entry and no row is written.
///
/// RED: preview a listed legacy member without offering the copy its
/// adoption (drop the `AdoptLegacyIdentityEntry` loop from
/// `preview_declared_entries`): the authoritative composition reads both
/// legacy members `NameHeldByWorker`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_decides_a_listed_legacy_member_as_after_its_adoption() {
    let mut mob = ApplyMob::new("preview-legacy").await;
    for spec in [
        durably_marked(identity_labelled("legacy", "legacy")),
        durably_marked(identity_labelled("moved", "moved")),
        worker_spec("raw"),
    ] {
        mob.handle
            .spawn_spec(spec)
            .await
            .expect("a host's member, seated before identity entries existed");
    }
    mob.stop().await;
    let roster = || {
        DeclaredRoster::partial([
            declared("legacy"),
            declared_as("moved", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("raw"),
        ])
    };
    for authority in [
        MobCompositionAuthority::Authoritative,
        MobCompositionAuthority::NonAuthoritative,
    ] {
        mob.restart_as(authority).await;
        assert_eq!(mob.phase().await, MobState::Stopped, "{authority:?}");
        let journal = mob.journal().await.len();
        let preview = mob.preview(roster()).await;
        assert!(preview.decided_as_resumed, "{authority:?}: {preview:?}");
        for (name, verdict) in [
            ("legacy", DeclaredEntryVerdict::Kept),
            ("moved", DeclaredEntryVerdict::RoleMigrationHeld),
            ("raw", DeclaredEntryVerdict::NameHeldByWorker),
        ] {
            assert_eq!(
                previewed_verdict(&preview, name),
                Some(verdict),
                "{name}, {authority:?}: {preview:?}"
            );
        }
        assert_eq!(
            mob.journal().await.len(),
            journal,
            "{authority:?}: a preview writes no row"
        );
        for name in ["legacy", "moved", "raw"] {
            assert!(mob.is_member(name).await, "{name} keeps its member");
            assert_eq!(
                mob.standing(name),
                None,
                "{name}, {authority:?}: a preview adopts nothing"
            );
        }
    }
}

/// The preview answers each identity for itself, as the apply does: an
/// identity declared twice and a first-boot request for an identity the
/// roster does not declare are refused typed, a declaration whose role does
/// not resolve in the mob's definition is undecided, and none of them keeps
/// another identity from its verdict.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_answers_each_identity_for_itself() {
    let mob = ApplyMob::new("preview-typed").await;
    let preview = mob
        .preview(
            DeclaredRoster::partial([
                declared("twice"),
                declared("twice"),
                DeclaredEntry::new(SpawnMemberSpec::new("no-such-role", id("unresolved"))),
                declared("fine"),
            ])
            .with_first_boot_request("undeclared", FirstBootRequest::Fresh),
        )
        .await;
    assert!(
        matches!(
            previewed(&preview, "twice"),
            DeclaredEntryPreview::Refused(DeclaredEntryRefusal::DuplicateDeclaration)
        ),
        "{preview:?}"
    );
    assert!(
        matches!(
            previewed(&preview, "undeclared"),
            DeclaredEntryPreview::Refused(DeclaredEntryRefusal::UndeclaredFirstBootRequest)
        ),
        "{preview:?}"
    );
    assert!(
        matches!(
            previewed(&preview, "unresolved"),
            DeclaredEntryPreview::Undecided(_)
        ),
        "{preview:?}"
    );
    assert_eq!(
        previewed_verdict(&preview, "fine"),
        Some(DeclaredEntryVerdict::SeatOwed),
        "{preview:?}"
    );
    assert_eq!(preview.entries.len(), 4, "{preview:?}");
    for name in ["twice", "unresolved", "fine", "undeclared"] {
        assert_eq!(mob.standing(name), None, "{name}: nothing is declared");
    }
}

/// The preview is the host's read: the agent lane is refused it, as it is
/// refused the apply. It opens no apply of the mob and waits for none: while
/// an apply of the mob is open (here held in the retirement its seal
/// started), the preview answers, where a second apply is refused
/// retryable. A mob that is completed has no next start to preview.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_is_the_hosts_read_and_opens_no_apply() {
    let mob = ApplyMob::new("preview-read").await;
    mob.apply(DeclaredRoster::complete([
        declared("listed"),
        declared("unlisted"),
    ]))
    .await;

    let on_the_agent_lane = mob
        .handle
        .clone()
        .with_command_authority(crate::control_policy::CommandAuthority::agent_lane());
    let denied = on_the_agent_lane
        .preview_declared_roster(DeclaredRoster::partial([declared("listed")]))
        .await;
    assert!(
        matches!(denied, Err(MobError::ScopeDenied(_))),
        "the agent lane is refused the preview: {denied:?}"
    );

    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("unlisted"),
        "retire-runtime-quiesce",
    );
    let sealing = {
        let handle = mob.handle.clone();
        tokio::spawn(async move {
            handle
                .apply_declared_roster(DeclaredRoster::complete([declared("listed")]))
                .await
        })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the running apply's seal retires the unlisted entry's member");
    let journal = mob.journal().await.len();
    let preview = mob
        .preview(DeclaredRoster::partial([
            declared("listed"),
            declared("other"),
        ]))
        .await;
    assert_eq!(
        previewed_verdict(&preview, "listed"),
        Some(DeclaredEntryVerdict::Kept),
        "{preview:?}"
    );
    assert_eq!(
        previewed_verdict(&preview, "other"),
        Some(DeclaredEntryVerdict::SeatOwed),
        "{preview:?}"
    );
    assert_eq!(mob.journal().await.len(), journal, "and writes nothing");
    hold.release();
    tokio::time::timeout(STEP, sealing)
        .await
        .expect("the running apply answers")
        .expect("the running apply's task")
        .expect("the running apply runs");

    tokio::time::timeout(STEP, mob.handle.complete())
        .await
        .expect("the completion answers")
        .expect("the mob completes");
    let completed = mob
        .handle
        .preview_declared_roster(DeclaredRoster::partial([declared("listed")]))
        .await;
    assert!(
        matches!(completed, Err(MobError::InvalidTransition { .. })),
        "a completed mob is not previewed: {completed:?}"
    );
}

/// Whether an apply's answer for one identity is the answer the previewed
/// verdict names. The match names every verdict and has no wildcard arm, so
/// a verdict added to the vocabulary does not compile until this says how
/// an apply answers it.
fn apply_answers_as_previewed(
    verdict: DeclaredEntryVerdict,
    outcome: &DeclaredEntryOutcome,
) -> bool {
    match verdict {
        DeclaredEntryVerdict::Kept => matches!(outcome, DeclaredEntryOutcome::Kept),
        DeclaredEntryVerdict::SeatOwed => matches!(
            outcome,
            DeclaredEntryOutcome::Seated { .. } | DeclaredEntryOutcome::Embodied { .. }
        ),
        DeclaredEntryVerdict::HostedOnFirstUse => {
            matches!(outcome, DeclaredEntryOutcome::HostedOnFirstUse)
        }
        DeclaredEntryVerdict::AwaitHeldCreation => {
            matches!(outcome, DeclaredEntryOutcome::AwaitingHeldCreation)
        }
        DeclaredEntryVerdict::PreparationPending => {
            matches!(outcome, DeclaredEntryOutcome::PreparationPending)
        }
        DeclaredEntryVerdict::RuntimeModeRestamp => {
            matches!(outcome, DeclaredEntryOutcome::Restamped { .. })
        }
        DeclaredEntryVerdict::RoleMigrate => {
            matches!(outcome, DeclaredEntryOutcome::RoleMigrated { .. })
        }
        DeclaredEntryVerdict::RoleRotate => {
            matches!(outcome, DeclaredEntryOutcome::RoleRotated { .. })
        }
        DeclaredEntryVerdict::RoleMigrationHeld => {
            matches!(outcome, DeclaredEntryOutcome::RoleMigrationHeld { .. })
        }
        DeclaredEntryVerdict::LifecycleInFlight => {
            matches!(outcome, DeclaredEntryOutcome::Deferred { .. })
        }
        DeclaredEntryVerdict::NameHeldByWorker => matches!(
            outcome,
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::NameHeldByWorker
            }
        ),
        DeclaredEntryVerdict::HostAdopted => matches!(
            outcome,
            DeclaredEntryOutcome::Refused {
                refusal: DeclaredEntryRefusal::HostAdopted
            }
        ),
        // The verdict of a store-owned identity's update (a declaration
        // under created custody) of an archived identity, or of one awaiting
        // its host's preparation: its row is the whole change, and the
        // apply answers no roster outcome for it. No roster's declaration
        // is given it, and no row below previews one.
        DeclaredEntryVerdict::RecordOnly => false,
    }
}

/// Apply `roster` again, within one step, while any of `names` is answered
/// deferred (a member step of its own still in flight).
async fn applied_once_settled(
    mob: &ApplyMob,
    roster: impl Fn() -> DeclaredRoster,
    names: &[&str],
) -> DeclaredRosterOutcome {
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let outcome = mob.apply(roster()).await;
        if !names.iter().any(|name| {
            matches!(
                answer(&outcome, name),
                DeclaredEntryOutcome::Deferred { .. }
            )
        }) {
            return outcome;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{names:?} stayed deferred: {outcome:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// For every verdict MobMachine gives a roster's declaration over a mob
/// whose sessions are durable, the preview of the stopped mob and the apply
/// made once the mob is lifted agree: a kept seat, an owed seat, an identity
/// hosted on its first use, one awaiting its held creation, one awaiting its
/// host's preparation, a restamp of the runtime mode, a declared role
/// migration, an undeclared role move (held) and a name a worker holds. The
/// candidate composition over the stopped store answers them through the
/// verdict MobMachine reports an authoritative composition would give
/// (`would_be`), the authoritative composition through its own verdict, and
/// both answer the same. The rotation, the lifecycle operation in flight and
/// the host's adoption have rows of their own below; `RecordOnly` is a
/// store-owned update's verdict, which no roster's declaration is given
/// (see `apply_answers_as_previewed`).
///
/// RED: decide the copy's declarations without its resume (drop the
/// `Resume` from `preview_declared_entries`): every identity reads
/// undecided. Post-process a verdict in the shell (answer `SeatOwed` for an
/// identity MobMachine answers `PreparationPending`): the apply answers it
/// pending, and the row names the identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_verdict_of_a_stopped_mobs_preview_is_the_applys_answer_once_it_is_lifted() {
    let mut mob = ApplyMob::new("preview-every-verdict").await;
    let seated = mob
        .apply(DeclaredRoster::partial([
            declared("kept"),
            declared("restamped"),
            declared("migrated"),
            declared("held-role"),
        ]))
        .await;
    for name in ["kept", "restamped", "migrated", "held-role"] {
        assert!(seated_on(&seated, name).is_some(), "{name}: {seated:?}");
    }
    // The members a restamp keeps on their own sessions have run.
    mob.wake("restamped").await;
    mob.wake("migrated").await;
    mob.handle
        .spawn_spec(worker_spec("worker-held"))
        .await
        .expect("a worker member");
    mob.stop().await;

    let roster = || {
        let mut placed = worker_spec("placed");
        placed.placement = Some(dsl::HostId("preview-every-verdict-host".to_string()));
        DeclaredRoster::partial(vec![
            declared("kept"),
            declared("owed"),
            DeclaredEntry::new(placed),
            declared("held-creation").with_held_creation(true),
            declared("prepared")
                .with_preparation(crate::identity::IdentityPreparationMode::Required),
            declared_as("restamped", "worker", crate::MobRuntimeMode::AutonomousHost),
            declared_as("migrated", "lead", crate::MobRuntimeMode::TurnDriven),
            declared_as("held-role", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("worker-held"),
        ])
        .with_role_migration("migrated", "worker")
    };
    let expected = [
        ("kept", DeclaredEntryVerdict::Kept),
        ("owed", DeclaredEntryVerdict::SeatOwed),
        ("placed", DeclaredEntryVerdict::HostedOnFirstUse),
        ("held-creation", DeclaredEntryVerdict::AwaitHeldCreation),
        ("prepared", DeclaredEntryVerdict::PreparationPending),
        ("restamped", DeclaredEntryVerdict::RuntimeModeRestamp),
        ("migrated", DeclaredEntryVerdict::RoleMigrate),
        ("held-role", DeclaredEntryVerdict::RoleMigrationHeld),
        ("worker-held", DeclaredEntryVerdict::NameHeldByWorker),
    ];

    for authority in [
        MobCompositionAuthority::NonAuthoritative,
        MobCompositionAuthority::Authoritative,
    ] {
        mob.restart_as(authority).await;
        assert_eq!(mob.phase().await, MobState::Stopped, "{authority:?}");
        let journal = mob.journal().await.len();
        let preview = mob.preview(roster()).await;
        assert!(preview.decided_as_resumed, "{authority:?}: {preview:?}");
        for (name, verdict) in expected {
            assert_eq!(
                previewed_verdict(&preview, name),
                Some(verdict),
                "{name}, {authority:?}: {preview:?}"
            );
        }
        assert_eq!(preview.entries.len(), expected.len(), "{preview:?}");
        assert_eq!(
            mob.journal().await.len(),
            journal,
            "{authority:?}: a preview writes no row"
        );
        assert_eq!(mob.phase().await, MobState::Stopped, "{authority:?}");
    }

    // The authoritative composition lifts the mob and applies the roster.
    mob.lift().await;
    let applied = applied_once_settled(&mob, roster, &["restamped", "migrated"]).await;
    for (name, verdict) in expected {
        assert!(
            apply_answers_as_previewed(verdict, answer(&applied, name)),
            "{name} was previewed {verdict:?} and applied {:?}",
            answer(&applied, name)
        );
    }
}

/// On a service whose member sessions live in memory only, a role move
/// rotates the member onto a fresh session. The stopped mob's preview
/// answers the rotation, and the apply made once the mob is lifted rotates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previewed_rotation_is_the_applys_answer_once_the_mob_is_lifted() {
    let mob = ApplyMob::new("preview-rotation").await;
    let seated = mob
        .apply(DeclaredRoster::partial([declared("rotating")]))
        .await;
    let (session, _) = seated_on(&seated, "rotating").expect("the identity is seated");
    mob.service.keep_member_sessions_in_memory();
    let roster = || {
        DeclaredRoster::partial([declared_as(
            "rotating",
            "lead",
            crate::MobRuntimeMode::TurnDriven,
        )])
    };
    mob.stop().await;
    let preview = mob.preview(roster()).await;
    assert!(preview.decided_as_resumed, "{preview:?}");
    assert_eq!(
        previewed_verdict(&preview, "rotating"),
        Some(DeclaredEntryVerdict::RoleRotate),
        "{preview:?}"
    );
    assert_eq!(
        mob.session("rotating").await,
        session,
        "a preview rotates nothing"
    );

    mob.lift().await;
    let applied = applied_once_settled(&mob, roster, &["rotating"]).await;
    assert!(
        apply_answers_as_previewed(
            DeclaredEntryVerdict::RoleRotate,
            answer(&applied, "rotating")
        ),
        "{applied:?}"
    );
    assert_ne!(mob.session("rotating").await, session);
}

/// A declared identity whose member's retirement is in flight is previewed
/// as the apply answers it: left to the next apply. (A lifecycle operation
/// in flight is a fact of a running mob: a Stop closes every one before the
/// mob reads stopped, so this row previews the running mob.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previewed_lifecycle_operation_in_flight_is_the_applys_deferral() {
    let mob = ApplyMob::new("preview-in-flight").await;
    mob.apply(DeclaredRoster::partial([declared("retiring")]))
        .await;
    let hold = crate::runtime::actor::retirement_stage_hold::install(
        &id("retiring"),
        "retire-runtime-quiesce",
    );
    let retiring = {
        let handle = mob.handle.clone();
        tokio::spawn(async move { handle.retire(id("retiring")).await })
    };
    tokio::time::timeout(STEP, hold.entered())
        .await
        .expect("the member's retirement is in flight");
    let roster = || DeclaredRoster::partial([declared("retiring")]);

    let preview = mob.preview(roster()).await;
    assert!(!preview.decided_as_resumed, "{preview:?}");
    assert_eq!(
        previewed_verdict(&preview, "retiring"),
        Some(DeclaredEntryVerdict::LifecycleInFlight),
        "{preview:?}"
    );
    let applied = mob.apply(roster()).await;
    assert!(
        apply_answers_as_previewed(
            DeclaredEntryVerdict::LifecycleInFlight,
            answer(&applied, "retiring")
        ),
        "{applied:?}"
    );

    hold.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement answers")
        .expect("the retirement's task")
        .expect("the member retires");
}

/// An identity a host adopted into its own management (an identity intent
/// row names it) is not the roster's to drive. The stopped mob's preview
/// answers the adoption, and the apply made once the mob is lifted refuses
/// the identity for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previewed_host_adoption_is_the_applys_refusal_once_the_mob_is_lifted() {
    let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        PersistentMockBuilder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "preview-host-adopted"),
        MobStorage::in_memory(),
    )
    .with_session_service(service)
    .create()
    .await
    .expect("create the mob");
    handle
        .spawn_spec(worker_spec("taken").with_entry_custody(true))
        .await
        .expect("the host declares its entry");
    let session = handle
        .resolve_bridge_session_id(&id("taken"))
        .await
        .expect("a session-backed member");
    super::member_history::adopt_existing_member(&handle, &id("taken"), &session, "worker").await;
    super::member_history::await_adoption_convergence(&handle, &id("taken")).await;
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");

    let roster = || DeclaredRoster::partial([declared("taken")]);
    let preview = tokio::time::timeout(STEP, handle.preview_declared_roster(roster()))
        .await
        .expect("the preview answers")
        .expect("the preview reads");
    assert!(preview.decided_as_resumed, "{preview:?}");
    assert_eq!(
        previewed_verdict(&preview, "taken"),
        Some(DeclaredEntryVerdict::HostAdopted),
        "{preview:?}"
    );

    tokio::time::timeout(STEP, handle.resume())
        .await
        .expect("the lift answers")
        .expect("the stop is lifted");
    let applied = tokio::time::timeout(STEP, handle.apply_declared_roster(roster()))
        .await
        .expect("the apply answers")
        .expect("the apply runs");
    assert!(
        apply_answers_as_previewed(DeclaredEntryVerdict::HostAdopted, answer(&applied, "taken")),
        "{applied:?}"
    );
}

/// The copy a preview decides on takes MobMachine's own resume, and that
/// step names what a resume of the mob realizes: its journal row, the
/// release of the run starts its Stop held, the reopening of its members'
/// peer ingress. The preview realizes none of it and changes nothing of the
/// live authority. The journal is row for row what it was. The actor's own
/// machine state, asked of the actor (not read from what it last published),
/// is what it was: the mob stopped and its members' run starts held. No
/// session is created or read and none becomes active, no member is seated,
/// and the mob's next apply opens: the preview left no apply open.
///
/// RED: realize the copy's effects (hand the transition of the copy's
/// `Resume` to the actor's effect realization, or take the step on the live
/// authority): the journal gains its resume marker and the actor's state
/// reads Running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_copy_of_a_roster_preview_resumes_and_none_of_its_effects_is_realized() {
    let mob = ApplyMob::new("preview-effects").await;
    mob.apply(DeclaredRoster::partial([declared("seated")]))
        .await;
    mob.stop().await;

    let kinds = |journal: &[MobEvent]| -> Vec<String> {
        journal
            .iter()
            .map(|event| format!("{:?}", event.kind))
            .collect()
    };
    let journal = kinds(&mob.journal().await);
    let live = mob
        .handle
        .query_machine_state()
        .await
        .expect("the actor's own machine state");
    assert_eq!(live.lifecycle_phase, dsl::MobPhase::Stopped);
    assert!(
        live.member_run_starts_held,
        "a stopped mob holds its members' run starts"
    );
    let reads = (
        mob.service.session_read_calls(),
        mob.service.persisted_session_load_call_count(),
    );
    let created = mob.service.recorded_create_requests().await.len();
    let active = mob.service.active_session_count().await;

    let preview = mob
        .preview(DeclaredRoster::partial([
            declared("seated"),
            declared("new"),
        ]))
        .await;
    assert!(preview.decided_as_resumed, "{preview:?}");
    assert_eq!(
        previewed_verdict(&preview, "seated"),
        Some(DeclaredEntryVerdict::Kept),
        "{preview:?}"
    );
    assert_eq!(
        previewed_verdict(&preview, "new"),
        Some(DeclaredEntryVerdict::SeatOwed),
        "{preview:?}"
    );

    // The copy's steps named effects, the resume's among them.
    let dropped: Vec<String> =
        crate::runtime::declared_apply::preview_dropped_effects_for_test(mob.handle.mob_id())
            .iter()
            .map(|effect| format!("{effect:?}"))
            .collect();
    assert!(
        dropped.iter().any(
            |effect| effect.starts_with("AppendLifecycleJournal") && effect.contains("Resumed")
        ),
        "the copy's resume names the resume's journal row: {dropped:?}"
    );
    for effect in ["ReleaseMemberRunStarts", "ReopenMemberPeerIngress"] {
        assert!(
            dropped.iter().any(|named| named.starts_with(effect)),
            "the copy's resume names {effect}: {dropped:?}"
        );
    }

    // None of them was realized, and the live authority is as it was.
    assert_eq!(
        kinds(&mob.journal().await),
        journal,
        "the journal is row for row what it was"
    );
    let now = mob
        .handle
        .query_machine_state()
        .await
        .expect("the actor's own machine state");
    assert!(now == live, "the actor's own machine state is what it was");
    assert_eq!(
        (
            mob.service.session_read_calls(),
            mob.service.persisted_session_load_call_count(),
        ),
        reads,
        "no session was read"
    );
    assert_eq!(
        mob.service.recorded_create_requests().await.len(),
        created,
        "no session was created"
    );
    assert_eq!(
        mob.service.active_session_count().await,
        active,
        "no session became active"
    );
    assert!(!mob.is_member("new").await, "no member was seated");
    assert_eq!(mob.phase().await, MobState::Stopped);

    // No apply was left open: once the stop is lifted, the next apply runs.
    mob.lift().await;
    let applied = mob.apply(DeclaredRoster::partial([declared("new")])).await;
    assert!(seated_on(&applied, "new").is_some(), "{applied:?}");
}

/// For an identity no member holds, the preview names the session its seat
/// would resume and the role that session was last built under
/// ([`DeclaredRosterPreview::resumes`]): the observation the apply decides
/// it over. Here five identities were seated, four of them ran, and the
/// roster stopped listing all five, so MobMachine holds an archived session
/// for each; the store then lost one of the sessions. Over the stopped mob,
/// for a candidate composition and for the authoritative one, the preview
/// names each identity's archived session, with the role it was built under
/// where a build created it, and no session for an identity that never
/// existed. The apply made once the mob is lifted seats each owed identity
/// on the session the preview named (under its declared role, where the
/// roster declares the migration from the role the session was built
/// under), holds the identity whose role move the roster does not declare
/// off its session, seats the identity whose session the store lost on a
/// fresh one with the notice, and seats the new identity on a fresh one.
///
/// RED: leave the observed sessions out of the preview (answer no
/// `resumes`): a host reads every owed seat as a fresh one, and the row
/// names the first identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_names_the_session_an_owed_seat_resumes() {
    let mut mob = ApplyMob::new("preview-resumes").await;
    let names = ["revived", "moved", "held-off", "never-woken", "purged"];
    let seated = mob
        .apply(DeclaredRoster::complete(names.map(declared)))
        .await;
    let sessions: BTreeMap<&str, SessionId> = names
        .iter()
        .map(|name| {
            let (session, _) =
                seated_on(&seated, name).unwrap_or_else(|| panic!("{name} is seated: {seated:?}"));
            (*name, session)
        })
        .collect();
    // Four of them have run: the session of each is one a build created,
    // and records the role it was built under.
    for name in ["revived", "moved", "held-off", "purged"] {
        mob.wake(name).await;
    }
    // The roster stops listing them: each is retired, and MobMachine records
    // the session its retirement archived.
    let unlisted = mob.apply(empty_roster()).await;
    assert_eq!(unlisted.unlisted.len(), names.len(), "{unlisted:?}");
    for name in names {
        assert_eq!(
            mob.archived_record(name),
            Some(dsl::SessionId::from_domain(&sessions[name])),
            "{name}"
        );
    }
    // The store's retention purges one archived session.
    mob.service
        .delete_persisted_session(&sessions["purged"])
        .await;
    mob.stop().await;

    let roster = || {
        DeclaredRoster::partial(vec![
            declared("revived"),
            declared_as("moved", "lead", crate::MobRuntimeMode::TurnDriven),
            declared_as("held-off", "lead", crate::MobRuntimeMode::TurnDriven),
            declared("never-woken"),
            declared("purged"),
            declared("new"),
        ])
        .with_role_migration("moved", "worker")
    };
    let expected = [
        ("revived", DeclaredEntryVerdict::SeatOwed),
        ("moved", DeclaredEntryVerdict::SeatOwed),
        ("held-off", DeclaredEntryVerdict::RoleMigrationHeld),
        ("never-woken", DeclaredEntryVerdict::SeatOwed),
        ("purged", DeclaredEntryVerdict::SeatOwed),
        ("new", DeclaredEntryVerdict::SeatOwed),
    ];
    let resumed = |name: &str, last_built_under: Option<&str>| DeclaredResume {
        session_id: sessions[name].clone(),
        last_built_under: last_built_under.map(ProfileName::from),
    };

    for authority in [
        MobCompositionAuthority::NonAuthoritative,
        MobCompositionAuthority::Authoritative,
    ] {
        mob.restart_as(authority).await;
        assert_eq!(mob.phase().await, MobState::Stopped, "{authority:?}");
        let journal = mob.journal().await.len();
        let preview = mob.preview(roster()).await;
        assert!(preview.decided_as_resumed, "{authority:?}: {preview:?}");
        for (name, verdict) in expected {
            assert_eq!(
                previewed_verdict(&preview, name),
                Some(verdict),
                "{name}, {authority:?}: {preview:?}"
            );
        }
        // A session a build created records the role it was built under.
        for name in ["revived", "moved", "held-off"] {
            assert_eq!(
                preview.resumes.get(&id(name)),
                Some(&resumed(name, Some("worker"))),
                "{name}, {authority:?}: {preview:?}"
            );
        }
        // A session no build created, and one the store no longer holds,
        // record none.
        for name in ["never-woken", "purged"] {
            assert_eq!(
                preview.resumes.get(&id(name)),
                Some(&resumed(name, None)),
                "{name}, {authority:?}: {preview:?}"
            );
        }
        assert_eq!(
            preview.resumes.get(&id("new")),
            None,
            "an identity that never existed resumes nothing: {preview:?}"
        );
        assert_eq!(
            mob.journal().await.len(),
            journal,
            "{authority:?}: a preview writes no row"
        );
        for name in names {
            assert_eq!(
                mob.archived_record(name),
                Some(dsl::SessionId::from_domain(&sessions[name])),
                "{name}, {authority:?}: a preview lets no archived session go"
            );
            assert!(
                !mob.is_member(name).await,
                "{name}, {authority:?}: a preview seats nothing"
            );
        }
    }

    // The authoritative composition lifts the mob and applies the roster:
    // each owed seat is taken on the session the preview named.
    mob.lift().await;
    let applied = mob.apply(roster()).await;
    for name in ["revived", "moved"] {
        assert_eq!(
            seated_on(&applied, name),
            Some((sessions[name].clone(), None)),
            "{name}: {applied:?}"
        );
    }
    assert_eq!(
        mob.role("moved").await,
        Some(ProfileName::from("lead")),
        "the declared migration seats the identity under its declared role"
    );
    assert!(
        matches!(
            answer(&applied, "held-off"),
            DeclaredEntryOutcome::RoleMigrationHeld { from, to }
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{applied:?}"
    );
    assert!(
        !mob.is_member("held-off").await,
        "a held role move seats nothing"
    );
    assert!(
        matches!(seated_on(&applied, "never-woken"), Some((_, None))),
        "{applied:?}"
    );
    let (purged, notice) = seated_on(&applied, "purged").expect("the identity is seated");
    assert_ne!(
        purged, sessions["purged"],
        "a session the store lost is not resumed"
    );
    assert_eq!(
        notice,
        Some(HistoryUnavailable::new(sessions["purged"].clone())),
        "{applied:?}"
    );
    let (new, notice) = seated_on(&applied, "new").expect("the identity is seated");
    assert!(
        !sessions.values().any(|session| *session == new),
        "a new identity is seated on a session of its own"
    );
    assert_eq!(notice, None, "{applied:?}");
}

/// A host awaits a roster preview from a task it spawned: the read is a
/// `Send` future, as a surface that serves it from a spawned request needs.
/// The roster holds more identities than one chunk, so the read waits for
/// more than one answer of the mob's actor.
///
/// RED: keep the preview's declarations as a lazy iterator over the roster
/// across the actor's answers (form each chunk's declarations while the
/// previous chunk is awaited): the read is no `Send` future and this row
/// does not compile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_roster_preview_is_awaited_from_a_spawned_task() {
    let mob = ApplyMob::new("preview-spawned").await;
    crate::runtime::declared_apply::set_declared_apply_chunk_for_test(mob.handle.mob_id(), 2);
    let names = ["first", "second", "third", "fourth", "fifth"];
    let roster = DeclaredRoster::complete(names.map(declared));
    let handle = mob.handle.clone();
    let preview = tokio::time::timeout(
        STEP,
        tokio::spawn(async move { handle.preview_declared_roster(roster).await }),
    )
    .await
    .expect("the preview answers")
    .expect("the task ends")
    .expect("the preview reads");
    for name in names {
        assert_eq!(
            previewed_verdict(&preview, name),
            Some(DeclaredEntryVerdict::SeatOwed),
            "{name}: {preview:?}"
        );
    }
}
