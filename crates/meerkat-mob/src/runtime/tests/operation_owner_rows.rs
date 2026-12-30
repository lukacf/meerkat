//! The hold of a member whose operation owner ended: who sets it, who may
//! lift it, and what a lift is aimed at.
//!
//! A member (the reporting member) is placed under the session of another
//! member of its mob (the owner), through
//! `MobHandle::spawn_spec_with_generated_owner_context`, so its dispatched
//! work reports to the owner's operation registry. An end of the owner's
//! registration marks the reporting member as one whose operation owner
//! ended; the rows read that mark, and the release that lifts it, from
//! MobMachine's state.
//!
//! The mark is set at each kind of end of the owner's registration: a
//! retire of the owner, a respawn of the owner onto a fresh session, and a
//! respawn of the owner on its own session.
//!
//! The hold is lifted by its host's release of the member from its
//! operation owner (`MobHandle::release_member_from_operation_owner` and its
//! form for one incarnation) and by nothing else: a release that puts the
//! member to rest leaves it, a caller that acts for an agent or holds no
//! scope for the verb is refused, and a release aimed at another
//! incarnation or session than the member's own answers stale.

use super::*;
use crate::control_policy::{CommandAuthority, MobControlPrincipal};
use crate::runtime::MemberReleaseDetail;

const STEP: Duration = Duration::from_mins(1);
const OWNER: &str = "owner";
const REPORTING: &str = "reporting";

fn reporting() -> AgentIdentity {
    AgentIdentity::from(REPORTING)
}

/// A running mob that holds the owner and the member that reports to it.
struct OwnedMob {
    handle: MobHandle,
    _service: Arc<MockSessionService>,
}

impl OwnedMob {
    fn definition(label: &str) -> MobDefinition {
        let mut definition = sample_definition();
        definition.id = MobId::from(format!("{}-owner-marks-{label}", test_mob_id()));
        definition
    }

    async fn new(label: &str) -> Self {
        let (handle, service) = create_test_mob(Self::definition(label)).await;
        let _adapter = service.enable_runtime_adapter();
        Self::populated(handle, service).await
    }

    /// The mob, the runtime store that can park a registration's close, and
    /// the mob journal that records which member the release applied to.
    async fn over_a_parking_store(
        label: &str,
    ) -> (
        Self,
        Arc<super::actor_isolation::FaultInjectingRuntimeStore>,
        Arc<dyn MobEventStore>,
    ) {
        let store = super::actor_isolation::FaultInjectingRuntimeStore::wrapping(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        ));
        let runtime_store: Arc<dyn meerkat_runtime::store::RuntimeStore> =
            Arc::clone(&store) as Arc<dyn meerkat_runtime::store::RuntimeStore>;
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(runtime_store, blob_store)
                .expect("the runtime is built over the store"),
        );
        let service = Arc::new(MockSessionService::new());
        service.set_runtime_adapter(adapter);
        let events: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        let handle = MobBuilder::new(
            Self::definition(label),
            MobStorage::with_events(events.clone()),
        )
        .with_session_service(service.clone())
        .create()
        .await
        .expect("the mob is created");
        (Self::populated(handle, service).await, store, events)
    }

    /// The owner and the member that reports to it, placed in `handle`'s
    /// mob.
    async fn populated(handle: MobHandle, service: Arc<MockSessionService>) -> Self {
        service.set_return_exact_run_result(true);
        let owner_session = handle
            .spawn(ProfileName::from("lead"), AgentIdentity::from(OWNER), None)
            .await
            .expect("the owner is placed")
            .bridge_session_id()
            .cloned()
            .expect("the owner is session-backed");
        let mut spec = SpawnMemberSpec::new("worker", REPORTING);
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        tokio::time::timeout(
            STEP,
            handle.spawn_spec_with_generated_owner_context(spec, owner_session),
        )
        .await
        .expect("the spawn under the owner answers")
        .expect("the reporting member is placed under its owner's session");
        Self {
            handle,
            _service: service,
        }
    }

    /// The mob with its owner retired: the reporting member is held.
    async fn held(label: &str) -> Self {
        let mob = Self::new(label).await;
        mob.retire_the_owner().await;
        mob
    }

    async fn retire_the_owner(&self) {
        tokio::time::timeout(STEP, self.handle.retire(AgentIdentity::from(OWNER)))
            .await
            .expect("the retire of the owner answers")
            .expect("the owner is retired");
        assert_eq!(
            self.facts(),
            (true, false),
            "the reporting member is marked and not released once its owner is retired"
        );
    }

    /// The runtime id and the fence MobMachine holds for the reporting
    /// member.
    fn incarnation(&self) -> (Option<String>, Option<u64>) {
        let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&reporting());
        let state = self.handle.machine_state_watch_rx.borrow();
        (
            state
                .identity_to_runtime
                .get(&identity)
                .map(|runtime| runtime.0.clone()),
            state
                .identity_runtime_fence_tokens
                .get(&identity)
                .map(|fence| fence.0),
        )
    }

    /// Whether MobMachine holds the reporting member as one whose
    /// operation owner ended, and as one its host released from it.
    fn facts(&self) -> (bool, bool) {
        let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&reporting());
        let state = self.handle.machine_state_watch_rx.borrow();
        (
            state.member_operation_owner_ended.contains(&identity),
            state.member_released_from_owner.contains(&identity),
        )
    }

    /// The reporting member's incarnation on its session, as it sits now.
    async fn scope(&self) -> crate::runtime::MemberDeliveryScope {
        self.handle
            .capture_member_delivery_scope(&reporting())
            .await
            .expect("the reporting member sits on a session")
    }
}

/// An answer of a release, printed.
fn answered(answer: &Result<MemberReleaseDetail, MobError>) -> String {
    match answer {
        Ok(detail) => format!("{detail:?}"),
        Err(error) => format!("refused ({error})"),
    }
}

/// What every mark row prints and requires: the member was not marked
/// before, the verb answered, and the member is marked and not released
/// after it.
fn assert_marked(what: &str, before: (bool, bool), answered: &str, after: (bool, bool)) {
    println!(
        "OPERATION OWNER MARK | at {what} of the member a reporting member's dispatched work \
         reports to: {answered} | the reporting member marked before={}, released before={} | \
         marked after={}, released after={}",
        before.0, before.1, after.0, after.1
    );
    assert!(
        !before.0 && !before.1,
        "the reporting member is neither marked nor released before {what}"
    );
    assert_eq!(answered, "ok", "{what} of the owner answers");
    assert!(
        after.0 && !after.1,
        "the reporting member is marked as one whose operation owner ended, and not released, \
         after {what} of its owner"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retire_of_the_owner_marks_the_member_that_reports_to_it() {
    let mob = OwnedMob::new("retire").await;
    let before = mob.facts();
    let answered = tokio::time::timeout(STEP, mob.handle.retire(AgentIdentity::from(OWNER)))
        .await
        .expect("the retire answers")
        .map_or_else(|error| format!("refused ({error})"), |()| "ok".to_string());
    assert_marked("a retire", before, &answered, mob.facts());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_respawn_of_the_owner_marks_the_member_that_reports_to_it() {
    let mob = OwnedMob::new("respawn").await;
    let before = mob.facts();
    let answered = tokio::time::timeout(STEP, mob.handle.respawn(AgentIdentity::from(OWNER), None))
        .await
        .expect("the respawn answers")
        .map_or_else(|error| format!("refused ({error:?})"), |_| "ok".to_string());
    assert_marked("a respawn", before, &answered, mob.facts());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_respawn_of_the_owner_on_its_own_session_marks_the_member_that_reports_to_it() {
    let mob = OwnedMob::new("same-session").await;
    let before = mob.facts();
    let answered = tokio::time::timeout(
        STEP,
        mob.handle.respawn_member(
            AgentIdentity::from(OWNER),
            MemberRespawn::new().with_runtime_mode(crate::MobRuntimeMode::TurnDriven),
        ),
    )
    .await
    .expect("the respawn on its own session answers")
    .map_or_else(|error| format!("refused ({error})"), |_| "ok".to_string());
    assert_marked(
        "a respawn on its own session",
        before,
        &answered,
        mob.facts(),
    );
}

// The four releases that put a member to rest say nothing about the owner
// its dispatched work reports to: each leaves the hold as it is. The
// release of the member from its operation owner lifts it: the mark goes
// and the release is recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_release_pair_lifts_the_hold_a_resting_release_leaves_it() {
    let mob = OwnedMob::held("resting").await;
    let scope = mob.scope().await;
    let by_name = mob.handle.release_member(&reporting()).await;
    let by_name_detailed = mob.handle.release_member_detailed(&reporting()).await;
    let at_scope = mob.handle.release_member_at_scope(&scope).await;
    let at_scope_detailed = mob.handle.release_member_at_scope_detailed(&scope).await;
    let after_resting = mob.facts();
    let lifted = mob
        .handle
        .release_member_from_operation_owner(&reporting())
        .await;
    let after_owner_release = mob.facts();
    println!(
        "WHO LIFTS THE HOLD | resting releases of a held member: by name {by_name:?}, by name \
         detailed {}, at scope {at_scope:?}, at scope detailed {} | marked, released after \
         them: {after_resting:?} | the release from its operation owner: {} | marked, released \
         after it: {after_owner_release:?}",
        answered(&by_name_detailed),
        answered(&at_scope_detailed),
        answered(&lifted),
    );
    assert!(
        by_name.is_ok()
            && by_name_detailed.is_ok()
            && at_scope.is_ok()
            && at_scope_detailed.is_ok(),
        "the resting releases answer"
    );
    assert_eq!(
        after_resting,
        (true, false),
        "a resting release leaves the mark and records no release"
    );
    assert_eq!(
        lifted.expect("the release from the operation owner answers"),
        MemberReleaseDetail::Released,
        "a release that lifts the hold answers released"
    );
    assert_eq!(
        after_owner_release,
        (false, true),
        "the release from the operation owner removes the mark and is recorded"
    );
}

// The release of a member from its operation owner is its host's word. A
// caller on the agent lane, and a console caller acting for an agent, is
// refused for want of a host scope, in both forms of the release, and the
// hold stands. The same callers' resting release is answered as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_release_for_an_agent_is_refused_and_leaves_the_hold() {
    let mob = OwnedMob::held("agent").await;
    let scope = mob.scope().await;
    let lanes = [
        ("the agent lane", CommandAuthority::agent_lane()),
        (
            "the console lane acting for an agent",
            CommandAuthority::principal_for_agent(MobControlPrincipal::Owner),
        ),
    ];
    for (lane, authority) in lanes {
        let handle = mob.handle.clone().with_command_authority(authority);
        let by_name = handle
            .release_member_from_operation_owner(&reporting())
            .await;
        let at_scope = handle
            .release_member_from_operation_owner_at_scope(&scope)
            .await;
        let resting = handle.release_member_detailed(&reporting()).await;
        let facts = mob.facts();
        println!(
            "OWNER RELEASE FOR AN AGENT | on {lane}: by name {}, at scope {}, a resting release \
             {} | marked, released after them: {facts:?}",
            answered(&by_name),
            answered(&at_scope),
            answered(&resting),
        );
        for (form, answer) in [("by name", &by_name), ("at scope", &at_scope)] {
            assert!(
                matches!(
                    answer,
                    Err(MobError::ScopeDenied(denial))
                        if denial.required == crate::control_policy::ControlScope::Retire
                ),
                "on {lane} the release from the operation owner {form} is refused for want of \
                 the host's scope, got {}",
                answered(answer)
            );
        }
        assert!(
            resting.is_ok(),
            "on {lane} a resting release of a member that is no identity entry is answered"
        );
        assert_eq!(facts, (true, false), "on {lane} the hold stands");
    }
}

// A principal that holds no scope for the verb sends no release from an
// operation owner: both forms are refused at the gate and the hold stands.
// The owner's own handle then lifts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_principal_without_the_retire_scope_cannot_send_an_owner_release() {
    let mob = OwnedMob::held("unscoped").await;
    let scope = mob.scope().await;
    let handle = mob
        .handle
        .clone()
        .with_command_authority(CommandAuthority::principal(MobControlPrincipal::Unresolved));
    let by_name = handle
        .release_member_from_operation_owner(&reporting())
        .await;
    let at_scope = handle
        .release_member_from_operation_owner_at_scope(&scope)
        .await;
    let refused = mob.facts();
    let owner = mob
        .handle
        .release_member_from_operation_owner(&reporting())
        .await;
    println!(
        "OWNER RELEASE WITHOUT A SCOPE | a principal with no scope: by name {}, at scope {} | \
         marked, released after them: {refused:?} | the mob's owner: {} | marked, released \
         after it: {:?}",
        answered(&by_name),
        answered(&at_scope),
        answered(&owner),
        mob.facts(),
    );
    for answer in [&by_name, &at_scope] {
        assert!(
            matches!(
                answer,
                Err(MobError::ScopeDenied(denial))
                    if denial.required == crate::control_policy::ControlScope::Retire
            ),
            "a principal without the scope is refused, got {}",
            answered(answer)
        );
    }
    assert_eq!(refused, (true, false), "the hold stands");
    assert_eq!(
        owner.expect("the owner's release answers"),
        MemberReleaseDetail::Released
    );
    assert_eq!(mob.facts(), (false, true), "the owner's release lifts it");
}

/// `scope` in its stored form with one fact changed, read back.
fn scope_with(
    scope: &crate::runtime::MemberDeliveryScope,
    change: impl FnOnce(&mut serde_json::Value),
) -> crate::runtime::MemberDeliveryScope {
    let mut value = scope.to_json_value();
    change(&mut value);
    crate::runtime::MemberDeliveryScope::from_json_value(value)
        .expect("the changed scope is still a whole scope")
}

// A release from the operation owner for one incarnation names the
// member's runtime id, its fence and its session. With any one of the
// three not the member's own, the release answers stale, nothing is
// recorded and the hold stands. The member's own scope is then answered
// for what it is: its live registration is closed and the release is
// recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_at_scope_with_one_fact_of_another_incarnation_answers_stale_and_leaves_the_hold()
{
    let mob = OwnedMob::held("one-fact").await;
    let own = mob.scope().await;
    let cases = [
        (
            "another runtime id",
            scope_with(&own, |value| {
                let generation = value["runtime_id"]["generation"]
                    .as_u64()
                    .expect("the stored runtime id holds its generation");
                value["runtime_id"]["generation"] = serde_json::json!(generation + 1);
            }),
        ),
        (
            "another fence",
            scope_with(&own, |value| {
                let fence = value["fence_token"]
                    .as_u64()
                    .expect("the stored scope holds its fence");
                value["fence_token"] = serde_json::json!(fence + 1);
            }),
        ),
        (
            "another session",
            scope_with(&own, |value| {
                value["session_id"] = serde_json::json!(SessionId::new());
            }),
        ),
    ];
    for (what, scope) in &cases {
        assert_ne!(scope, &own, "the case names {what}");
        let answer = mob
            .handle
            .release_member_from_operation_owner_at_scope(scope)
            .await;
        let facts = mob.facts();
        println!(
            "OWNER RELEASE AIMED ELSEWHERE | at a scope with {what}: {} | marked, released \
             after it: {facts:?}",
            answered(&answer)
        );
        assert_eq!(
            answer.expect("the release answers"),
            MemberReleaseDetail::Stale,
            "a release aimed at {what} answers stale"
        );
        assert_eq!(
            facts,
            (true, false),
            "a release aimed at {what} leaves the hold"
        );
    }
    let at_scope = mob
        .handle
        .release_member_from_operation_owner_at_scope(&own)
        .await;
    let after_at_scope = mob.facts();
    println!(
        "OWNER RELEASE AT THE MEMBER'S OWN SCOPE | of the live member: {} | marked, released \
         after it: {after_at_scope:?}",
        answered(&at_scope),
    );
    assert_eq!(
        at_scope.expect("the release at the member's own scope answers"),
        MemberReleaseDetail::Released,
        "the member's own scope is current: its live registration is closed"
    );
    assert_eq!(
        after_at_scope,
        (false, true),
        "and the release that closed it is recorded: the hold is lifted"
    );
}

// A release from the operation owner for one incarnation records only
// when it closed the member's live registration. On a held member that is
// dormant it closes nothing: it answers that nothing was released and the
// hold stands, though its scope is the member's own. The release by name
// of the same member records and lifts the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_at_scope_of_a_dormant_held_member_records_nothing_and_the_release_by_name_lifts_the_hold()
 {
    let mob = OwnedMob::held("dormant").await;
    let own = mob.scope().await;
    mob.handle
        .release_member(&reporting())
        .await
        .expect("the held member is put to rest");
    // The close of the registration reaches MobMachine as the runtime's own
    // release of it: the member is dormant once that is applied.
    let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&reporting());
    let mut state = mob.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        state.wait_for(|state| {
            state.member_materialization.get(&identity)
                == Some(&crate::machines::mob_machine::MemberMaterializationPhase::Dormant)
        }),
    )
    .await
    .expect("the release of the registration reaches MobMachine")
    .expect("the mob's state is watched");
    assert_eq!(
        mob.scope().await,
        own,
        "on the same incarnation and session"
    );
    let at_scope = mob
        .handle
        .release_member_from_operation_owner_at_scope(&own)
        .await;
    let after_at_scope = mob.facts();
    let by_name = mob
        .handle
        .release_member_from_operation_owner(&reporting())
        .await;
    let after_by_name = mob.facts();
    println!(
        "OWNER RELEASE OF A DORMANT HELD MEMBER | at its own scope {} | marked, released after \
         it: {after_at_scope:?} | by name {} | marked, released after it: {after_by_name:?}",
        answered(&at_scope),
        answered(&by_name),
    );
    assert_eq!(
        at_scope.expect("the release at the member's own scope answers"),
        MemberReleaseDetail::NothingToRelease,
        "a release for one incarnation that closes nothing records nothing"
    );
    assert_eq!(after_at_scope, (true, false), "and leaves the hold");
    assert_eq!(
        by_name.expect("the release by name answers"),
        MemberReleaseDetail::Released,
        "the release by name records"
    );
    assert_eq!(after_by_name, (false, true), "and lifts the hold");
}

/// A release by name of the reporting member (from its operation owner, or
/// the resting one), called on a task of its own once the store parks the
/// end of that member's registration: the release is admitted and its
/// close waits inside the store.
async fn release_held_at_its_close(
    mob: &OwnedMob,
    store: &super::actor_isolation::FaultInjectingRuntimeStore,
    from_operation_owner: bool,
) -> tokio::task::JoinHandle<Result<MemberReleaseDetail, MobError>> {
    let session = mob.scope().await.session_id().clone();
    store.park_unregister_finalizations(&session);
    let release = tokio::spawn({
        let handle = mob.handle.clone();
        async move {
            if from_operation_owner {
                handle
                    .release_member_from_operation_owner(&reporting())
                    .await
            } else {
                handle.release_member_detailed(&reporting()).await
            }
        }
    });
    tokio::time::timeout(STEP, async {
        while store.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the release's close reaches the store and waits there");
    release
}

// A release by name is aimed at the incarnation that sat when it was
// admitted. The row holds the release between its admission and the step
// that records it: the runtime store parks the end of the member's
// registration, so the release's own close waits inside the store. While
// it waits, a respawn of the member on its own session is asked for and
// does not commit: the member's runtime id and fence are unchanged. That
// is a bounded observation (the row looks for two seconds), not a proof
// that it never would. The store then lets the close finish: the release
// is recorded for the incarnation it was admitted for and answers
// released, and the hold is lifted. The row then prints what the waiting
// respawn did and what the member holds after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_by_name_is_recorded_for_the_incarnation_it_was_admitted_for_and_a_respawn_waits_behind_its_close()
 {
    let (mob, store, _events) = OwnedMob::over_a_parking_store("pinned").await;
    mob.retire_the_owner().await;
    let admitted_for = mob.incarnation();
    let release = release_held_at_its_close(&mob, &store, true).await;

    let mut respawn = tokio::spawn({
        let handle = mob.handle.clone();
        async move {
            handle
                .respawn_member(
                    reporting(),
                    MemberRespawn::new().with_runtime_mode(crate::MobRuntimeMode::TurnDriven),
                )
                .await
                .map(|_| ())
        }
    });
    let answered_while_held = tokio::time::timeout(Duration::from_secs(2), &mut respawn)
        .await
        .is_ok();
    let sits_while_held = mob.incarnation();
    let settled_while_held = release.is_finished();
    let facts_while_held = mob.facts();

    store.release_unregister_finalizations();
    let answer = tokio::time::timeout(STEP, release)
        .await
        .expect("the release answers once its close finishes")
        .expect("the release's task ends");
    let facts_after_release = mob.facts();
    let respawned = if answered_while_held {
        "answered while the close waited".to_string()
    } else {
        match tokio::time::timeout(STEP, respawn).await {
            Ok(Ok(Ok(()))) => "committed after the close".to_string(),
            Ok(Ok(Err(error))) => format!("refused after the close ({error})"),
            Ok(Err(error)) => format!("its task failed ({error})"),
            Err(_) => "not answered after the close".to_string(),
        }
    };
    let sits_after = mob.incarnation();
    let facts_after_respawn = mob.facts();
    println!(
        "OWNER RELEASE PINNED AT ADMISSION | admitted for {admitted_for:?} | while its close \
         waited: a respawn on its own session answered={answered_while_held}, the member sits \
         as {sits_while_held:?}, the release settled={settled_while_held}, marked, released \
         {facts_while_held:?} | the release then answered {} | marked, released after it: \
         {facts_after_release:?} | the respawn {respawned}; the member then sits as \
         {sits_after:?}, marked, released {facts_after_respawn:?}",
        answered(&answer)
    );
    assert!(
        !answered_while_held && !settled_while_held,
        "neither the respawn nor the release answers while the close waits"
    );
    assert_eq!(
        sits_while_held, admitted_for,
        "the member's runtime id and fence are unchanged while the close waits"
    );
    assert_eq!(
        facts_while_held,
        (true, false),
        "the hold stands while the close waits"
    );
    assert_eq!(
        answer.expect("the release answers"),
        MemberReleaseDetail::Released,
        "the release is recorded for the incarnation it was admitted for"
    );
    assert_eq!(
        facts_after_release,
        (false, true),
        "the mark is removed and the release recorded: the hold is lifted"
    );
}

/// A retire waits behind a release that is closing the same member's
/// registration. The journal keeps the release even after retirement has
/// removed the member's session binding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_waits_for_the_release_by_name_to_record_the_members_session() {
    let (mob, store, events) = OwnedMob::over_a_parking_store("retired").await;
    mob.retire_the_owner().await;
    let member = reporting();
    let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&member);
    let session = mob.scope().await.session_id().clone();
    let release = release_held_at_its_close(&mob, &store, true).await;
    let mut parked = mob
        .handle
        .lifecycle_observations
        .parked_member_controls
        .subscribe();
    let before = parked.borrow().get(&member).copied().unwrap_or(0);
    let retire = tokio::spawn({
        let handle = mob.handle.clone();
        let member = member.clone();
        async move { handle.retire(member).await }
    });
    let retire_parked = matches!(
        tokio::time::timeout(
            STEP,
            parked.wait_for(|counts| counts.get(&member).copied().unwrap_or(0) > before),
        )
        .await,
        Ok(Ok(_))
    );
    let binding = mob
        .handle
        .machine_state_watch_rx
        .borrow()
        .member_session_bindings
        .get(&identity)
        .cloned();
    let both_pending = !retire.is_finished() && !release.is_finished();
    store.release_unregister_finalizations();
    assert!(
        retire_parked && both_pending,
        "the actor parked the retire behind the held close"
    );
    assert_eq!(binding.map(|id| id.0), Some(session.to_string()));
    let released = tokio::time::timeout(STEP, release)
        .await
        .expect("release answers")
        .expect("release task ends");
    assert_eq!(
        released.expect("release succeeds"),
        MemberReleaseDetail::Released
    );
    let retired = tokio::time::timeout(STEP, retire)
        .await
        .expect("retire answers")
        .expect("retire task ends");
    let journal = events
        .replay_journal()
        .await
        .expect("the journal is readable");
    let sessions: Vec<_> = journal
        .records
        .iter()
        .filter_map(|row| match &row.kind {
            crate::event::MobJournalRecordKind::MemberOperationOwnerRecorded(record)
                if record.agent_identity == member
                    && record.record == crate::event::MemberOperationOwnerRecord::Released =>
            {
                Some(record.session_id.as_ref())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        sessions,
        vec![Some(&session)],
        "only the original session's release was recorded"
    );
    retired.expect("the parked retire succeeds after the release");
    assert!(mob.incarnation().0.is_none(), "the retired member is gone");
}

/// A controlling mob over real comms with a member placed on a scripted
/// host, a local owner, and a local member that reports to the owner and
/// is wired to the placed member (and, when asked, to a second local
/// member). The owner is retired: the reporting member is held and live,
/// with its wiring in place.
struct HeldAndWired {
    host: super::placement_support::ScriptedHostPeer,
    controlling: super::placement_support::ControllingMob,
    remote: AgentIdentity,
    local_peer: Option<AgentIdentity>,
}

impl HeldAndWired {
    async fn new(label: &str, with_a_local_peer: bool) -> Self {
        Self::built(label, with_a_local_peer, true).await
    }

    /// The same mob; with `retire_the_owner` false the owner is left as it
    /// is, so the reporting member is NOT held (a contrast).
    async fn built(label: &str, with_a_local_peer: bool, retire_the_owner: bool) -> Self {
        use super::placement_support;
        let host = placement_support::spawn_scripted_host_peer(&format!("{label}-host")).await;
        let receiver = Arc::new(
            placement_support::spawn_peer_comms_endpoint(&format!("{label}-remote"), true, None)
                .await,
        );
        host.script_member_identity("remote", placement_support::member_identity_of(&receiver));
        host.bind_member_endpoint("remote", Arc::clone(&receiver));
        let controlling = placement_support::create_controlling_mob(label).await;
        let report = controlling.bind_scripted(&host).await;
        controlling
            .spawn_placed("worker", "remote", &report.host_id)
            .await
            .expect("the placed member is spawned");
        let handle = &controlling.handle;
        let remote = AgentIdentity::from("remote");
        let owner_session = tokio::time::timeout(
            STEP,
            handle.spawn(
                ProfileName::from("worker"),
                AgentIdentity::from(OWNER),
                None,
            ),
        )
        .await
        .expect("the owner's spawn answers")
        .expect("the owner is placed")
        .bridge_session_id()
        .cloned()
        .expect("the owner is session-backed");
        tokio::time::timeout(
            STEP,
            handle.spawn_spec_with_generated_owner_context(
                SpawnMemberSpec::new("worker", REPORTING),
                owner_session,
            ),
        )
        .await
        .expect("the spawn under the owner answers")
        .expect("the reporting member is placed under its owner's session");
        tokio::time::timeout(STEP, handle.wire(reporting(), remote.clone()))
            .await
            .expect("the wire answers")
            .expect("the reporting member is wired to the placed member");
        let local_peer = if with_a_local_peer {
            let peer = AgentIdentity::from("peer");
            tokio::time::timeout(
                STEP,
                handle.spawn(ProfileName::from("worker"), peer.clone(), None),
            )
            .await
            .expect("the local peer's spawn answers")
            .expect("the local peer is placed");
            tokio::time::timeout(STEP, handle.wire(reporting(), peer.clone()))
                .await
                .expect("the wire answers")
                .expect("the reporting member is wired to the local peer");
            Some(peer)
        } else {
            None
        };
        if retire_the_owner {
            tokio::time::timeout(STEP, handle.retire(AgentIdentity::from(OWNER)))
                .await
                .expect("the retire of the owner answers")
                .expect("the owner is retired");
        }
        let mob = Self {
            host,
            controlling,
            remote,
            local_peer,
        };
        assert_eq!(
            mob.facts(),
            (retire_the_owner, false),
            "the reporting member is held once its owner is retired, and only then"
        );
        mob
    }

    fn handle(&self) -> &MobHandle {
        &self.controlling.handle
    }

    fn identity() -> crate::machines::mob_machine::AgentIdentity {
        crate::machines::mob_machine::AgentIdentity::from_domain(&reporting())
    }

    /// Marked, released, as MobMachine holds the reporting member.
    fn facts(&self) -> (bool, bool) {
        let identity = Self::identity();
        let state = self.handle().machine_state_watch_rx.borrow();
        (
            state.member_operation_owner_ended.contains(&identity),
            state.member_released_from_owner.contains(&identity),
        )
    }

    fn phase(&self) -> Option<crate::machines::mob_machine::MemberMaterializationPhase> {
        self.handle()
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&Self::identity())
            .copied()
    }

    /// Whether MobMachine holds the edge between the reporting member and
    /// `other`.
    fn edge_held(&self, other: &AgentIdentity) -> bool {
        let edge = crate::machines::mob_machine::WiringEdge::new(
            Self::identity(),
            crate::machines::mob_machine::AgentIdentity::from_domain(other),
        );
        self.handle()
            .machine_state_watch_rx
            .borrow()
            .wiring_edges
            .iter()
            .any(|held| held == &edge)
    }

    /// Wait until MobMachine holds the reporting member in `phase`.
    async fn reached(
        &self,
        phase: crate::machines::mob_machine::MemberMaterializationPhase,
    ) -> bool {
        let identity = Self::identity();
        let mut state = self.handle().machine_state_watch_rx.clone();
        let waited = tokio::time::timeout(
            STEP,
            state.wait_for(|state| state.member_materialization.get(&identity) == Some(&phase)),
        )
        .await;
        waited.is_ok_and(|reached| reached.is_ok())
    }

    fn shut_down(self) {
        self.host.shutdown();
    }
}

fn said(answer: &Result<Result<(), MobError>, tokio::time::error::Elapsed>) -> String {
    match answer {
        Ok(Ok(())) => "ok".to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "not answered".to_string(),
    }
}

// A member that is live and wired to a member placed on another host stays
// live while that wiring exists: a release of it is refused as unsupported
// for its mode. The release from its operation owner is refused in the
// same way, in both its forms, and sends nothing: the hold stands. A wire
// of the held member is refused too, because its operation owner ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_member_wired_to_a_placed_member_is_not_released_while_that_wiring_exists() {
    let _guard = super::placement_support::REAL_COMMS_TEST_LOCK.lock().await;
    let mob = HeldAndWired::new("owner-held-pinned", false).await;
    let handle = mob.handle();
    let scope = handle
        .capture_member_delivery_scope(&reporting())
        .await
        .expect("the reporting member sits on a session");
    let by_name = handle
        .release_member_from_operation_owner(&reporting())
        .await;
    let at_scope = handle
        .release_member_from_operation_owner_at_scope(&scope)
        .await;
    let resting = handle.release_member_detailed(&reporting()).await;
    let wired_again =
        tokio::time::timeout(STEP, handle.wire(reporting(), mob.remote.clone())).await;
    let after = (mob.facts(), mob.phase(), mob.edge_held(&mob.remote));
    println!(
        "OWNER RELEASE OF A MEMBER WIRED TO A PLACED MEMBER | by name {}, at scope {}, a resting \
         release {} | a wire of the held member to the placed member again: {} | marked, \
         released, its phase, the edge held after them: {after:?}",
        answered(&by_name),
        answered(&at_scope),
        answered(&resting),
        said(&wired_again),
    );
    for (form, answer) in [
        ("by name", &by_name),
        ("at scope", &at_scope),
        ("resting", &resting),
    ] {
        assert!(
            matches!(answer, Err(MobError::UnsupportedForMode { .. })),
            "while wired to a placed member the release {form} is refused as unsupported for \
             the mode, got {}",
            answered(answer)
        );
    }
    assert!(
        matches!(wired_again, Ok(Err(MobError::MemberOperationOwnerEnded))),
        "a wire of the held member is refused because its operation owner ended, got {}",
        said(&wired_again)
    );
    assert_eq!(
        after,
        (
            (true, false),
            Some(crate::machines::mob_machine::MemberMaterializationPhase::Live),
            true
        ),
        "the hold stands, the member is live and the wiring is in place"
    );
    mob.shut_down();
}

// The way out for such a member: its host removes the wiring to the placed
// member, which a held member's ended operation owner does not refuse, and
// then releases it by name. The release closes the member's live
// registration and is recorded: the member is dormant and no longer held,
// its next wake makes it live, and it can be wired again.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_member_wired_to_a_placed_member_is_unwired_and_then_released_by_name() {
    let _guard = super::placement_support::REAL_COMMS_TEST_LOCK.lock().await;
    let mob = HeldAndWired::new("owner-held-unwired", false).await;
    let handle = mob.handle();
    let unwired = tokio::time::timeout(STEP, handle.unwire(reporting(), mob.remote.clone())).await;
    let after_unwire = (mob.facts(), mob.phase(), mob.edge_held(&mob.remote));
    let released = tokio::time::timeout(
        STEP,
        handle.release_member_from_operation_owner(&reporting()),
    )
    .await;
    let released_said = match &released {
        Ok(answer) => answered(answer),
        Err(_) => "not answered".to_string(),
    };
    let dormant = mob
        .reached(crate::machines::mob_machine::MemberMaterializationPhase::Dormant)
        .await;
    let after_release = (mob.facts(), mob.phase());
    let woken = match tokio::time::timeout(STEP, handle.ensure_member_live(&reporting())).await {
        Ok(Ok(())) => "ended live".to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "not answered".to_string(),
    };
    let after_wake = (mob.facts(), mob.phase());
    let wired_again =
        tokio::time::timeout(STEP, handle.wire(reporting(), mob.remote.clone())).await;
    let edge_again = mob.edge_held(&mob.remote);
    println!(
        "UNWIRE AND RELEASE OF A HELD MEMBER WIRED TO A PLACED MEMBER | the removal of the \
         wiring answers {} | marked, released, its phase, the edge held after it: \
         {after_unwire:?} | the release by name then: {released_said}, dormant \
         reached={dormant} | marked, released, its phase after it: {after_release:?} | its next \
         wake {woken} | marked, released, its phase after the wake: {after_wake:?} | a wire to \
         the placed member again: {}, the edge held={edge_again}",
        said(&unwired),
        said(&wired_again),
    );
    assert!(
        matches!(unwired, Ok(Ok(()))),
        "the wiring of the held member to the placed member is removed, got {}",
        said(&unwired)
    );
    assert_eq!(
        after_unwire,
        (
            (true, false),
            Some(crate::machines::mob_machine::MemberMaterializationPhase::Live),
            false
        ),
        "the edge is gone, and the member is still held and live"
    );
    assert_eq!(
        released_said,
        answered(&Ok(MemberReleaseDetail::Released)),
        "once the wiring is removed the release by name is recorded"
    );
    assert!(dormant, "the release closed the member's live registration");
    assert_eq!(
        after_release,
        (
            (false, true),
            Some(crate::machines::mob_machine::MemberMaterializationPhase::Dormant)
        ),
        "the member is dormant and no longer held"
    );
    assert_eq!(woken, "ended live", "its next wake makes it live");
    assert_eq!(
        after_wake.1,
        Some(crate::machines::mob_machine::MemberMaterializationPhase::Live),
        "the member is live after the wake"
    );
    assert!(
        matches!(wired_again, Ok(Ok(()))) && edge_again,
        "the released member reports to a live operation owner again: it is wired, got {}",
        said(&wired_again)
    );
    mob.shut_down();
}

/// What a bounded lifecycle call answered.
type Answered = Result<Result<(), MobError>, tokio::time::error::Elapsed>;

/// Whether the wired member's comms runtime held a trust row of the
/// retiring member before the retire, and after it answered (`None`: its
/// comms runtime or the retiring member's peer id could not be read).
type TrustRowOfThePeer = (Option<bool>, Option<bool>);

/// A member's marked, released, its phase, and whether its edge is held.
type MemberAfter = (
    (bool, bool),
    Option<crate::machines::mob_machine::MemberMaterializationPhase>,
    bool,
);

/// Retire the local member the reporting member is wired to, with the
/// reporting member held (its owner retired) or not, and print what the
/// retire answers and what is left: whether the edge was held before, the
/// retire's answer, and the reporting member's facts, phase and edge after.
async fn local_peer_retired(
    label: &str,
    held: bool,
) -> (
    bool,
    Answered,
    MemberAfter,
    TrustRowOfThePeer,
    Option<String>,
) {
    let mob = HeldAndWired::built(label, true, held).await;
    let handle = mob.handle();
    let peer = mob.local_peer.clone().expect("the local peer is placed");
    let edge_before = mob.edge_held(&peer);
    // Printed only: the trust rows the held member's comms runtime holds,
    // and whether one of them is the retiring member's, before and after.
    let service: Arc<dyn crate::MobSessionService> = mob.controlling.service.clone();
    let peer_id_of = |identity: AgentIdentity| {
        let service = Arc::clone(&service);
        async move {
            let session = handle.resolve_bridge_session_id(&identity).await?;
            let comms = service.comms_runtime(&session).await?;
            comms.peer_id().map(|id| id.to_string())
        }
    };
    let trust_rows = || {
        let service = Arc::clone(&service);
        async move {
            let session = handle.resolve_bridge_session_id(&reporting()).await?;
            let comms = service.comms_runtime(&session).await?;
            Some(
                comms
                    .peers()
                    .await
                    .iter()
                    .map(|peer| peer.peer_id.to_string())
                    .collect::<Vec<_>>(),
            )
        }
    };
    let peer_id = peer_id_of(peer.clone()).await;
    let rows_before = trust_rows().await;
    let retired = tokio::time::timeout(STEP, handle.retire(peer.clone())).await;
    let after = (mob.facts(), mob.phase(), mob.edge_held(&peer));
    let rows_after = trust_rows().await;
    let holds_peer = |rows: &Option<Vec<String>>| {
        rows.as_ref()
            .zip(peer_id.as_ref())
            .map(|(rows, id)| rows.contains(id))
    };
    println!(
        "RETIRE OF A MEMBER WIRED TO A LIVE MEMBER | that member held={held} | the edge held \
         before it={edge_before} | the retire answers {} | that member's marked, released, its \
         phase, the edge held after it: {after:?} | its trust rows before the retire: {:?}, one \
         of them the retiring member's={:?} | after it: {:?}, one of them the retired \
         member's={:?}",
        said(&retired),
        rows_before.as_ref().map(Vec::len),
        holds_peer(&rows_before),
        rows_after.as_ref().map(Vec::len),
        holds_peer(&rows_after),
    );
    let trust_row = (holds_peer(&rows_before), holds_peer(&rows_after));
    // A member that is not held is still served after its neighbour's
    // retirement: a turn the host hands to it is admitted and answers.
    let turn_after = if held {
        None
    } else {
        Some(match handle.member(&reporting()).await {
            Ok(member) => match tokio::time::timeout(
                STEP,
                member.internal_turn("a turn after the neighbour's retirement"),
            )
            .await
            {
                Ok(Ok(_)) => "ok".to_string(),
                Ok(Err(error)) => format!("refused ({error})"),
                Err(_) => "not answered".to_string(),
            },
            Err(error) => format!("no member handle ({error})"),
        })
    };
    println!(
        "RETIRE OF A MEMBER WIRED TO A LIVE MEMBER | that member held={held} | a turn the host \
         hands to it after the retire: {turn_after:?}"
    );
    mob.shut_down();
    (edge_before, retired, after, trust_row, turn_after)
}

// A member wired to a held member that is live is retired: the retire
// answers, MobMachine no longer holds the edge, the held member's comms
// runtime no longer trusts the retired member, and the held member stays
// as it was, live and held.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_wired_to_a_held_live_member_is_retired() {
    let _guard = super::placement_support::REAL_COMMS_TEST_LOCK.lock().await;
    let (edge_before, retired, after, trust_row, _turn_after) =
        local_peer_retired("owner-held-peer-retired", true).await;
    assert!(edge_before, "the member is wired to the held member");
    assert!(
        matches!(retired, Ok(Ok(()))),
        "the member wired to the held member is retired, got {}",
        said(&retired)
    );
    assert_eq!(
        after,
        (
            (true, false),
            Some(crate::machines::mob_machine::MemberMaterializationPhase::Live),
            false
        ),
        "the edge is gone and the held member is as it was"
    );
    assert_eq!(
        trust_row,
        (Some(true), Some(false)),
        "the held member trusted the retiring member before the retire and no longer does after it"
    );
}

// The same retire with the wired member not held (its owner is not
// retired): the retire answers, the edge is gone, that member's comms
// runtime no longer trusts the retired member, and a turn the host hands
// to it afterwards is admitted and answers.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_wired_to_a_live_member_that_is_not_held_is_retired() {
    let _guard = super::placement_support::REAL_COMMS_TEST_LOCK.lock().await;
    let (edge_before, retired, after, trust_row, turn_after) =
        local_peer_retired("owner-kept-peer-retired", false).await;
    assert!(edge_before, "the member is wired to the other member");
    assert!(
        matches!(retired, Ok(Ok(()))),
        "the member is retired, got {}",
        said(&retired)
    );
    assert_eq!(
        after,
        (
            (false, false),
            Some(crate::machines::mob_machine::MemberMaterializationPhase::Live),
            false
        ),
        "the edge is gone and the other member is live and not held"
    );
    assert_eq!(
        trust_row,
        (Some(true), Some(false)),
        "the other member trusted the retiring member before the retire and no longer does after it"
    );
    assert_eq!(
        turn_after.as_deref(),
        Some("ok"),
        "the other member is still served after its neighbour's retirement"
    );
}

// A mob that was destroyed takes no release: the release from the
// operation owner, by name and at a scope captured before the destroy,
// is refused and records nothing: the facts MobMachine last held for the
// member are as the destroy left them, which cleared them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_from_the_owner_sent_to_a_destroyed_mob_is_refused_and_records_nothing() {
    let mob = OwnedMob::held("destroyed").await;
    let scope = mob.scope().await;
    let held = mob.facts();
    let destroyed = match tokio::time::timeout(STEP, mob.handle.destroy()).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Err(_) => "not answered".to_string(),
    };
    let after_destroy = mob.facts();
    let by_name = tokio::time::timeout(
        STEP,
        mob.handle.release_member_from_operation_owner(&reporting()),
    )
    .await;
    let at_scope = tokio::time::timeout(
        STEP,
        mob.handle
            .release_member_from_operation_owner_at_scope(&scope),
    )
    .await;
    let said =
        |answer: &Result<Result<MemberReleaseDetail, MobError>, tokio::time::error::Elapsed>| {
            match answer {
                Ok(answer) => answered(answer),
                Err(_) => "not answered".to_string(),
            }
        };
    let after = mob.facts();
    println!(
        "OWNER RELEASE SENT TO A DESTROYED MOB | marked, released before the destroy: {held:?} | \
         the destroy {destroyed}, marked, released after it: {after_destroy:?} | by name {}, at \
         scope {} | marked, released as last held: {after:?}",
        said(&by_name),
        said(&at_scope),
    );
    assert_eq!(held, (true, false), "the member is held before the destroy");
    assert_eq!(destroyed, "ok", "the mob is destroyed");
    for (form, answer) in [("by name", &by_name), ("at scope", &at_scope)] {
        assert!(
            matches!(answer, Ok(Err(_))),
            "a destroyed mob refuses the release {form}, got {}",
            said(answer)
        );
    }
    assert_eq!(
        (after, after.1),
        (after_destroy, false),
        "and nothing is recorded for the member: its facts are as the destroy left them"
    );
}

// ---------------------------------------------------------------------
// The hold through a load of the mob.
// ---------------------------------------------------------------------

/// The owner and the reporting member in a mob whose storage the row keeps,
/// so that the mob can be loaded again: over a cold-restarted session
/// service (a new process) or over the same one (this process, with the
/// members' sessions still live).
struct LoadedMob {
    keys: tempfile::TempDir,
    storage: MobStorage,
    mob: OwnedMob,
}

/// How a row loads the mob again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadAgain {
    /// Over a cold-restarted session service, with the default restore
    /// policy.
    NewProcess,
    /// Over a cold-restarted session service, with the eager restore
    /// policy: the load builds every member it may build.
    NewProcessEager,
    /// Over the same session service: the members' sessions are still
    /// live when the load begins.
    SameProcess,
}

impl LoadedMob {
    async fn new(label: &str) -> Self {
        let keys = tempfile::tempdir().expect("a comms identity root");
        let storage = MobStorage::in_memory();
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let handle = MobBuilder::new(OwnedMob::definition(label), storage.clone())
            .with_session_service(service.clone())
            .with_member_comms_identity_root(keys.path())
            .create()
            .await
            .expect("the mob is created");
        Self {
            keys,
            storage,
            mob: OwnedMob::populated(handle, service).await,
        }
    }

    /// Load the mob again and say what the load answered. A load that
    /// answers leaves the row on the new handle.
    async fn load_again(&mut self, how: LoadAgain) -> String {
        let service = if how == LoadAgain::SameProcess {
            Arc::clone(&self.mob._service)
        } else {
            let restarted = Arc::new(
                self.mob
                    ._service
                    .cold_restart_preserving_durable_state()
                    .await,
            );
            let _ = restarted.enable_runtime_adapter();
            restarted
        };
        crash_stop_and_release_routes(self.mob.handle.clone()).await;
        let mut builder = MobBuilder::for_resume(self.storage.clone())
            .with_session_service(service.clone())
            .with_member_comms_identity_root(self.keys.path())
            .notify_orchestrator_on_resume(false);
        if how == LoadAgain::NewProcessEager {
            builder =
                builder.with_member_restore_policy(crate::runtime::MemberRestorePolicy::Eager);
        }
        match tokio::time::timeout(STEP, Box::pin(builder.resume())).await {
            Ok(Ok(handle)) => {
                self.mob = OwnedMob {
                    handle,
                    _service: service,
                };
                "ok".to_string()
            }
            Ok(Err(error)) => format!("failed ({error})"),
            Err(_) => "not answered".to_string(),
        }
    }

    /// What MobMachine holds for the reporting member: marked, released,
    /// its residency phase, and whether a restore failure is recorded for
    /// it.
    fn seen(&self) -> String {
        let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&reporting());
        let state = self.mob.handle.machine_state_watch_rx.borrow();
        format!(
            "marked={} released={} phase={:?} restore failure={}",
            state.member_operation_owner_ended.contains(&identity),
            state.member_released_from_owner.contains(&identity),
            state.member_materialization.get(&identity),
            state.member_restore_failures.contains_key(&identity)
        )
    }

    /// One wake of the reporting member with a limit of its own, in words.
    async fn wake(&self) -> String {
        match tokio::time::timeout(STEP, self.mob.handle.ensure_member_live(&reporting())).await {
            Ok(Ok(())) => "ended live".to_string(),
            Ok(Err(MobError::MemberOperationOwnerEnded)) => {
                "refused: operation owner ended".to_string()
            }
            Ok(Err(error)) => format!("refused ({error})"),
            Err(_) => "not answered".to_string(),
        }
    }

    /// The host's release of the reporting member from its operation owner,
    /// by name, with a limit of its own, in words.
    async fn release_by_name(&self) -> String {
        match tokio::time::timeout(
            STEP,
            self.mob
                .handle
                .release_member_from_operation_owner(&reporting()),
        )
        .await
        {
            Ok(Ok(detail)) => format!("{detail:?}"),
            Ok(Err(error)) => format!("refused ({error})"),
            Err(_) => "not answered".to_string(),
        }
    }
}

/// What a held member's row reads through one load: the load's answer,
/// what MobMachine holds for the member after it, its wake, the release by
/// name, what is held after the release, then a second load in a new
/// process, what is held after that and the member's wake.
async fn held_through_a_load(label: &str, how: LoadAgain) -> Vec<String> {
    let mut loaded = LoadedMob::new(label).await;
    loaded.mob.retire_the_owner().await;
    let before = loaded.seen();
    let load = loaded.load_again(how).await;
    if load != "ok" {
        return vec![format!("before: {before}"), format!("the load: {load}")];
    }
    let after_the_load = loaded.seen();
    let wake = loaded.wake().await;
    let after_the_wake = loaded.seen();
    let release = loaded.release_by_name().await;
    let after_the_release = loaded.seen();
    let second = loaded.load_again(LoadAgain::NewProcess).await;
    let after_the_second_load = if second == "ok" {
        loaded.seen()
    } else {
        "not read".to_string()
    };
    let wake_after = if second == "ok" {
        loaded.wake().await
    } else {
        "not asked".to_string()
    };
    vec![
        format!("before: {before}"),
        format!("the load: {load}"),
        format!("after the load: {after_the_load}"),
        format!("its wake: {wake}"),
        format!("after the wake: {after_the_wake}"),
        format!("the release by name: {release}"),
        format!("after the release: {after_the_release}"),
        format!("a second load, in a new process: {second}"),
        format!("after the second load: {after_the_second_load}"),
        format!("its wake then: {wake_after}"),
    ]
}

/// What every one of the three rows below expects: the load answers, the
/// member is still held after it and is neither built nor recorded broken,
/// its wake is refused with the answer that its operation owner ended and
/// changes nothing, the release by name lifts the hold, the release is
/// still recorded after a second load, and the member then wakes.
fn held_and_then_released(before_phase: &str) -> Vec<String> {
    let held = "marked=true released=false phase=Some(Dormant) restore failure=false";
    let released = "marked=false released=true phase=Some(Dormant) restore failure=false";
    vec![
        format!(
            "before: marked=true released=false phase=Some({before_phase}) restore failure=false"
        ),
        "the load: ok".to_string(),
        format!("after the load: {held}"),
        "its wake: refused: operation owner ended".to_string(),
        format!("after the wake: {held}"),
        "the release by name: Released".to_string(),
        format!("after the release: {released}"),
        "a second load, in a new process: ok".to_string(),
        format!("after the second load: {released}"),
        "its wake then: ended live".to_string(),
    ]
}

// A held member through a load of the mob in a new process, under the
// default restore policy: the hold is read from the mob's journal, the load
// builds nothing for the member, and the release by name made after the
// load is still recorded after the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_member_is_held_after_a_load_in_a_new_process_and_its_release_outlives_the_next() {
    let seen = held_through_a_load("held-new-process", LoadAgain::NewProcess).await;
    println!(
        "HELD THROUGH A LOAD IN A NEW PROCESS | {}",
        seen.join(" | ")
    );
    assert_eq!(seen, held_and_then_released("Live"));
}

// The same under the eager restore policy, where the load builds every
// member it may build: the held member is not built and is not recorded
// broken for being held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_member_is_not_built_and_not_broken_by_an_eager_load_in_a_new_process() {
    let seen = held_through_a_load("held-new-process-eager", LoadAgain::NewProcessEager).await;
    println!(
        "HELD THROUGH AN EAGER LOAD IN A NEW PROCESS | {}",
        seen.join(" | ")
    );
    assert_eq!(seen, held_and_then_released("Live"));
}

// The same when the mob is loaded again in the same process, where the
// held member's session is still live when the load begins: the load
// answers, and the member is held and not built under that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_member_whose_session_is_still_live_is_held_after_a_load_in_the_same_process() {
    let seen = held_through_a_load("held-same-process", LoadAgain::SameProcess).await;
    println!(
        "HELD THROUGH A LOAD IN THE SAME PROCESS | {}",
        seen.join(" | ")
    );
    assert_eq!(seen, held_and_then_released("Live"));
}

// The mark follows the registry of the owner's registration.
//
// A member's dispatched work reports to the operations registry of its
// owner's registration. A close of that registration retires the registry
// for good, whichever verb made the close: a release that puts the owner to
// rest, the owner's own release from an operation owner, a retire. The
// member that reports to it is marked at the close's settle, and its next
// dispatch is refused until its host releases it by name. Waking the owner
// again gives the owner a new registry and rebinds nobody. A close that
// retired the registry and then failed leaves the mark; a release that is
// refused retires nothing and marks nobody. The rows ask the registry
// itself (`OpsLifecycleRegistry::owner_admission`), on the registry object
// taken before the close.

/// How a row closes the owner's registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerClose {
    /// `MobHandle::release_member_detailed`: the release that puts the
    /// owner to rest.
    Resting,
    /// `MobHandle::release_member_from_operation_owner`, sent for the owner
    /// itself.
    FromOperationOwner,
    /// `MobHandle::retire`.
    Retire,
}

fn pair_result_spec() -> BoundedResultSpec {
    BoundedResultSpec::new("reporting-pair", 256).expect("bounded spec")
}

/// What became of one piece of dispatched work, in words.
async fn work_outcome(turn: crate::runtime::WorkTurnHandle, text: &str) -> String {
    match tokio::time::timeout(STEP, turn.wait_bounded(pair_result_spec()))
        .await
        .expect("the dispatched work ends")
    {
        Ok(result) if result.result().result().text() == text => "done".to_string(),
        Ok(_) => "done with another text".to_string(),
        Err(error) => format!("failed ({:?})", error.failure()),
    }
}

/// A turn-driven owner (idle between its turns, so a release closes its
/// registration at once) and the member that reports to it, with the
/// owner's registry taken before any close.
struct ReportingPair {
    handle: MobHandle,
    service: Arc<MockSessionService>,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    owner_session: SessionId,
    owner_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    reporter_session: SessionId,
}

impl ReportingPair {
    async fn new(label: &str) -> Self {
        let (handle, service) = create_test_mob(OwnedMob::definition(label)).await;
        let adapter = service.enable_runtime_adapter();
        Self::placed(handle, service, adapter).await
    }

    /// The same pair over a runtime store that can fail the end of a
    /// registration, with that store.
    async fn over_a_faulting_store(
        label: &str,
    ) -> (
        Self,
        Arc<super::actor_isolation::FaultInjectingRuntimeStore>,
    ) {
        let store = super::actor_isolation::FaultInjectingRuntimeStore::wrapping(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        ));
        let runtime_store: Arc<dyn meerkat_runtime::store::RuntimeStore> =
            Arc::clone(&store) as Arc<dyn meerkat_runtime::store::RuntimeStore>;
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(runtime_store, blob_store)
                .expect("the runtime is built over the store"),
        );
        let service = Arc::new(MockSessionService::new());
        service.set_runtime_adapter(Arc::clone(&adapter));
        let handle = MobBuilder::new(OwnedMob::definition(label), MobStorage::in_memory())
            .with_session_service(service.clone())
            .create()
            .await
            .expect("the mob is created");
        (Self::placed(handle, service, adapter).await, store)
    }

    async fn placed(
        handle: MobHandle,
        service: Arc<MockSessionService>,
        adapter: Arc<meerkat_runtime::MeerkatMachine>,
    ) -> Self {
        service.set_return_exact_run_result(true);
        let mut owner = SpawnMemberSpec::new("lead", OWNER);
        owner.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        tokio::time::timeout(STEP, handle.spawn_spec(owner))
            .await
            .expect("the owner's spawn answers")
            .expect("the owner is placed");
        let owner_session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(OWNER))
            .await
            .expect("the owner is session-backed");
        let owner_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> = adapter
            .ops_lifecycle_registry(&owner_session)
            .await
            .expect("the runtime holds the registry of the owner's registration");
        let mut spec = SpawnMemberSpec::new("worker", REPORTING);
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        tokio::time::timeout(
            STEP,
            handle.spawn_spec_with_generated_owner_context(spec, owner_session.clone()),
        )
        .await
        .expect("the spawn under the owner answers")
        .expect("the reporting member is placed under its owner's session");
        let reporter_session = handle
            .resolve_bridge_session_id(&reporting())
            .await
            .expect("the reporting member is session-backed");
        Self {
            handle,
            service,
            adapter,
            owner_session,
            owner_registry,
            reporter_session,
        }
    }

    /// The admission of the registry taken before any close, as the
    /// registry answers it.
    fn admission(&self) -> String {
        format!("{:?}", self.owner_registry.owner_admission())
    }

    /// Whether MobMachine holds the reporting member as one whose
    /// operation owner ended, and as one its host released from it.
    fn facts(&self) -> (bool, bool) {
        let identity = crate::machines::mob_machine::AgentIdentity::from_domain(&reporting());
        let state = self.handle.machine_state_watch_rx.borrow();
        (
            state.member_operation_owner_ended.contains(&identity),
            state.member_released_from_owner.contains(&identity),
        )
    }

    /// How many operations of the reporting member `registry` holds.
    fn reporter_operations_in(
        &self,
        registry: &Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
    ) -> usize {
        use meerkat_core::ops_lifecycle::{OperationKind, OperationSource};

        let source = OperationSource::session_child(self.reporter_session.clone());
        registry
            .list_operations()
            .expect("the registry lists its operations")
            .into_iter()
            .filter(|operation| {
                operation.kind == OperationKind::MobMemberChild
                    && operation.operation_source.as_ref() == Some(&source)
            })
            .count()
    }

    /// The registry the runtime holds for the owner's session now: whether
    /// it is the object taken before the close, its admission, and how many
    /// operations of the reporting member it holds. `None` when the runtime
    /// holds no registry for that session.
    async fn registry_now(&self) -> Option<(bool, String, usize)> {
        let registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> = self
            .adapter
            .ops_lifecycle_registry(&self.owner_session)
            .await?;
        Some((
            std::ptr::addr_eq(Arc::as_ptr(&registry), Arc::as_ptr(&self.owner_registry)),
            format!("{:?}", registry.owner_admission()),
            self.reporter_operations_in(&registry),
        ))
    }

    /// Close the owner's registration and say what the verb answered.
    async fn close(&self, how: OwnerClose) -> String {
        let owner = AgentIdentity::from(OWNER);
        match how {
            OwnerClose::Resting => answered(
                &tokio::time::timeout(STEP, self.handle.release_member_detailed(&owner))
                    .await
                    .expect("the release of the owner answers"),
            ),
            OwnerClose::FromOperationOwner => answered(
                &tokio::time::timeout(
                    STEP,
                    self.handle.release_member_from_operation_owner(&owner),
                )
                .await
                .expect("the release of the owner from an operation owner answers"),
            ),
            OwnerClose::Retire => tokio::time::timeout(STEP, self.handle.retire(owner))
                .await
                .expect("the retire of the owner answers")
                .map_or_else(|error| format!("refused ({error})"), |()| "ok".to_string()),
        }
    }

    /// Admit one piece of work for `member`, or say how it was refused.
    async fn admit(
        &self,
        member: AgentIdentity,
        text: &str,
    ) -> Result<crate::runtime::WorkTurnHandle, String> {
        tokio::time::timeout(
            STEP,
            self.handle.start_work_for_identity_bounded(
                member,
                WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal),
                HandlingMode::Queue,
                pair_result_spec(),
            ),
        )
        .await
        .expect("the dispatch answers")
        .map_err(|error| match error {
            MobError::MemberOperationOwnerEnded => "refused: operation owner ended".to_string(),
            error => format!("refused ({error})"),
        })
    }

    /// One piece of the reporting member's own work, to its end: "done", or
    /// how it was refused.
    async fn dispatch(&self, text: &str) -> String {
        match self.admit(reporting(), text).await {
            Ok(turn) => work_outcome(turn, text).await,
            Err(refused) => refused,
        }
    }

    /// One wake of `member`, in words.
    async fn wake(&self, member: &str) -> String {
        tokio::time::timeout(
            STEP,
            self.handle.ensure_member_live(&AgentIdentity::from(member)),
        )
        .await
        .expect("the wake answers")
        .map_or_else(|error| format!("refused ({error})"), |()| "ok".to_string())
    }

    /// The host's release of the reporting member from its operation owner,
    /// by name.
    async fn release_the_reporter(&self) -> String {
        answered(
            &tokio::time::timeout(
                STEP,
                self.handle
                    .release_member_from_operation_owner(&reporting()),
            )
            .await
            .expect("the release of the reporting member answers"),
        )
    }
}

const REFUSED_OWNER_ENDED: &str = "refused: operation owner ended";

/// What every way of closing the owner's registration comes to: the close
/// retires the registry, the reporting member is marked and its next
/// dispatch is refused; an owner that still stands is woken again with a
/// new registry that holds nothing of the reporting member, which stays
/// marked and refused; the host's release of the reporting member by name
/// and its wake serve it again.
async fn a_close_of_the_owner_holds_the_member_that_reports_to_it(label: &str, how: OwnerClose) {
    let pair = ReportingPair::new(label).await;
    let before = (
        pair.admission(),
        pair.facts(),
        pair.dispatch("work before the close").await,
    );
    let closed = pair.close(how).await;
    let at_settle = (pair.admission(), pair.facts());
    let refused = pair.dispatch("work after the close").await;
    let owner_stands = matches!(
        pair.handle.get_member(&AgentIdentity::from(OWNER)).await,
        Ok(Some(_))
    );
    let woken = if owner_stands {
        Some((
            pair.wake(OWNER).await,
            pair.registry_now().await,
            pair.facts(),
            pair.dispatch("work after the owner's wake").await,
        ))
    } else {
        None
    };
    let released = pair.release_the_reporter().await;
    let after_release = pair.facts();
    let reporter_woken = pair.wake(REPORTING).await;
    let served = pair.dispatch("work after the release by name").await;
    println!(
        "CLOSED OWNER | {how:?} | before the close: registry {}, marked and released {:?}, \
         dispatch {} | the close answered: {closed} | at its settle: registry {}, marked and \
         released {:?} | the next dispatch: {refused} | the owner woken again (its wake, its \
         registry now as same object, admission and operations of the reporting member, marked \
         and released, the next dispatch): {woken:?} | the release of the reporting member by \
         name: {released}, marked and released {after_release:?} | its wake: {reporter_woken} | \
         its next dispatch: {served}",
        before.0, before.1, before.2, at_settle.0, at_settle.1
    );
    assert_eq!(
        before,
        ("Ok(Open)".to_string(), (false, false), "done".to_string()),
        "before the close the registry is open, the reporting member is not marked and its work \
         is done"
    );
    assert_eq!(
        closed,
        if how == OwnerClose::Retire {
            "ok"
        } else {
            "Released"
        },
        "the verb closes the owner's registration"
    );
    assert_eq!(
        at_settle.0, "Ok(Retired)",
        "the close retired the registry of the owner's registration"
    );
    assert_eq!(
        at_settle.1,
        (true, false),
        "the reporting member is marked, and not released, once the registry of its owner's \
         registration is retired, whichever verb closed it"
    );
    assert_eq!(refused, REFUSED_OWNER_ENDED, "its next dispatch is refused");
    assert_eq!(
        owner_stands,
        how != OwnerClose::Retire,
        "a released owner stands; a retired one is gone"
    );
    if let Some((owner_woken, registry, facts, dispatch)) = woken {
        assert_eq!(owner_woken, "ok", "the owner is woken again");
        assert_eq!(
            registry,
            Some((false, "Ok(Open)".to_string(), 0)),
            "the woken owner has a new registry, open, with no operation of the reporting member"
        );
        assert_eq!(
            facts,
            (true, false),
            "the owner's wake leaves the reporting member marked"
        );
        assert_eq!(
            dispatch, REFUSED_OWNER_ENDED,
            "and its dispatch is still refused: nothing rebinds it to the woken owner"
        );
    }
    assert_eq!(
        released, "Released",
        "the host's release of the reporting member by name answers"
    );
    assert_eq!(
        after_release,
        (false, true),
        "the release lifts the mark and is recorded"
    );
    assert_eq!(reporter_woken, "ok", "the released member is woken");
    assert_eq!(served, "done", "and its work is done again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_release_of_the_owner_holds_the_member_that_reports_to_it() {
    a_close_of_the_owner_holds_the_member_that_reports_to_it("close-resting", OwnerClose::Resting)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_of_the_owner_from_an_operation_owner_holds_the_member_that_reports_to_it() {
    a_close_of_the_owner_holds_the_member_that_reports_to_it(
        "close-from-owner",
        OwnerClose::FromOperationOwner,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_of_a_turn_driven_owner_holds_the_member_that_reports_to_it() {
    a_close_of_the_owner_holds_the_member_that_reports_to_it("close-retire", OwnerClose::Retire)
        .await;
}

/// A close that retired the registry of the owner's registration and then
/// failed (the store refuses the end of the registration) leaves the mark:
/// the registry's state decides, not the verb's answer.
async fn a_failed_close_that_retired_the_registry_keeps_the_mark(label: &str, how: OwnerClose) {
    use super::actor_isolation::UnregisterFinalizationFault;

    let (pair, store) = ReportingPair::over_a_faulting_store(label).await;
    store.fail_unregister_finalizations(
        &pair.owner_session,
        Some(UnregisterFinalizationFault::WriteFailed),
    );
    let closed = pair.close(how).await;
    let at_settle = (pair.admission(), pair.facts());
    let refused = pair.dispatch("work after the failed close").await;
    store.fail_unregister_finalizations(&pair.owner_session, None);
    println!(
        "FAILED CLOSE | {how:?} | the close answered: {closed} | at its settle: registry {}, \
         marked and released {:?} | the next dispatch: {refused}",
        at_settle.0, at_settle.1
    );
    assert!(
        closed.starts_with("refused"),
        "the close answers the store's failure: {closed}"
    );
    assert_eq!(
        at_settle.0, "Ok(Retired)",
        "the failed close had retired the registry of the owner's registration"
    );
    assert_eq!(
        at_settle.1,
        (true, false),
        "the reporting member is marked: the registry of its owner's registration is retired, \
         whatever the close answered"
    );
    assert_eq!(refused, REFUSED_OWNER_ENDED, "its next dispatch is refused");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resting_release_that_fails_after_it_retired_the_registry_keeps_the_mark() {
    a_failed_close_that_retired_the_registry_keeps_the_mark("failed-resting", OwnerClose::Resting)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_from_an_operation_owner_that_fails_after_it_retired_the_registry_keeps_the_mark()
{
    a_failed_close_that_retired_the_registry_keeps_the_mark(
        "failed-from-owner",
        OwnerClose::FromOperationOwner,
    )
    .await;
}

/// Even when a member has no outstanding turn, the operation registry
/// used by a reporter survives a late release for a build edit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_build_edits_cannot_release_an_operations_owner() {
    let pair = ReportingPair::new("refused-build-release").await;
    let owner = AgentIdentity::from(OWNER);
    let registration = pair
        .adapter
        .current_session_registration_witness(&pair.owner_session)
        .await
        .unwrap();
    let result = pair
        .handle
        .release_member_for_build_update(&owner, registration.incarnation_id())
        .await;
    assert!(
        matches!(result, Err(MobError::IdentityChangeRefused { .. })),
        "{result:?}"
    );
    assert_eq!(pair.admission(), "Ok(Open)");
    assert_eq!(pair.facts(), (false, false));
    assert_eq!(pair.dispatch("work after the refused edit").await, "done");
}

/// A release of the owner that is refused (the owner's session holds work
/// in flight) closes nothing: the registry stays open and nobody is marked,
/// for either release.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_of_the_owner_that_is_refused_retires_nothing_and_marks_nobody() {
    const OWNERS_WORK: &str = "the owner's own work, held in the executor";
    let pair = ReportingPair::new("refused-release").await;
    let mut held = pair.service.held_start_turn_entries();
    let held_before = *held.borrow_and_update();
    pair.service.hold_start_turns();
    let owners_turn = pair
        .admit(AgentIdentity::from(OWNER), OWNERS_WORK)
        .await
        .expect("the owner's own work is admitted");
    tokio::time::timeout(STEP, held.wait_for(|entries| *entries > held_before))
        .await
        .expect("the owner's turn enters the executor's hold")
        .expect("the hold's signal stays open");
    let resting = pair.close(OwnerClose::Resting).await;
    let from_owner = pair.close(OwnerClose::FromOperationOwner).await;
    let at_settle = (pair.admission(), pair.facts());
    pair.service.release_held_start_turns();
    let owners_work = work_outcome(owners_turn, OWNERS_WORK).await;
    let served = pair.dispatch("work after the refused releases").await;
    println!(
        "REFUSED RELEASE | resting: {resting} | from an operation owner: {from_owner} | after \
         them: registry {}, marked and released {:?} | the owner's held work: {owners_work} | the \
         reporting member's next dispatch: {served}",
        at_settle.0, at_settle.1
    );
    assert!(
        resting.starts_with("refused") && from_owner.starts_with("refused"),
        "both releases are refused while the owner's session holds work in flight"
    );
    assert_eq!(
        at_settle,
        ("Ok(Open)".to_string(), (false, false)),
        "a refused release retires nothing and marks nobody"
    );
    assert_eq!(owners_work, "done", "the owner's held work is done");
    assert_eq!(served, "done", "the reporting member's work is still done");
}

/// Work the reporting member was given before its owner ended runs to its
/// end and answers its caller while the member is held; only work
/// dispatched after the end is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_admitted_before_the_owners_end_is_done_while_the_member_is_held() {
    const FIRST: &str = "first work, held in the executor when the owner ends";
    const SECOND: &str = "second work, admitted behind the first before the owner ends";
    let pair = ReportingPair::new("admitted-before").await;
    let mut held = pair.service.held_start_turn_entries();
    let held_before = *held.borrow_and_update();
    pair.service.hold_start_turns();
    let first = pair
        .admit(reporting(), FIRST)
        .await
        .expect("the first work is admitted while the owner is live");
    tokio::time::timeout(STEP, held.wait_for(|entries| *entries > held_before))
        .await
        .expect("the first work enters the executor's hold")
        .expect("the hold's signal stays open");
    let second = pair
        .admit(reporting(), SECOND)
        .await
        .expect("the second work is admitted while the owner is live");
    let closed = pair.close(OwnerClose::Retire).await;
    let at_settle = (pair.admission(), pair.facts());
    pair.service.release_held_start_turns();
    let first_done = work_outcome(first, FIRST).await;
    let second_done = work_outcome(second, SECOND).await;
    let still = pair.facts();
    let later = pair.dispatch("work dispatched after the owner's end").await;
    println!(
        "ADMITTED BEFORE THE END | the retire of the owner answered: {closed} | at its settle: \
         registry {}, marked and released {:?} | the first work: {first_done} | the second \
         work: {second_done} | marked and released after both: {still:?} | work dispatched \
         after the end: {later}",
        at_settle.0, at_settle.1
    );
    assert_eq!(closed, "ok", "the owner is retired");
    assert_eq!(
        at_settle,
        ("Ok(Retired)".to_string(), (true, false)),
        "the reporting member is held from the owner's end"
    );
    assert_eq!(
        (first_done.as_str(), second_done.as_str()),
        ("done", "done"),
        "work admitted before the owner's end runs to its end and answers its caller"
    );
    assert_eq!(
        still,
        (true, false),
        "the member is still held after that work"
    );
    assert_eq!(
        later, REFUSED_OWNER_ENDED,
        "work dispatched after the owner's end is refused"
    );
}

// A release that meets a registration another call is closing.
//
// The runtime answers such a release that the registration is already
// closing, without joining that close. The release then asks for the close
// again until that close has ended, in its own close and no longer
// than a member's retire may take, and only then asks the registry: a
// registry the other close retired marks the reporting member, once,
// whichever call wrote the mark. Past the bound the release answers that a
// lifecycle operation is still in progress and marks nobody; the member is
// marked when the mob takes the release the runtime publishes at that
// close's end. A second release of the same member does not meet the first
// one's close: it waits behind it and finds the member dormant.

impl ReportingPair {
    /// The same pair with the mob's journal in hand.
    async fn with_its_journal(label: &str) -> (Self, Arc<dyn MobEventStore>) {
        let service = Arc::new(MockSessionService::new());
        let adapter = service.enable_runtime_adapter();
        let events: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        let handle = MobBuilder::new(
            OwnedMob::definition(label),
            MobStorage::with_events(Arc::clone(&events)),
        )
        .with_session_service(service.clone())
        .create()
        .await
        .expect("the mob is created");
        (Self::placed(handle, service, adapter).await, events)
    }

    /// Wait, within the row's step, until the registry taken before any
    /// close reads retired.
    async fn registry_retired(&self) -> bool {
        tokio::time::timeout(STEP, async {
            while self.admission() != "Ok(Retired)" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok()
    }

    /// Wait, no longer than `bound`, until MobMachine holds the reporting
    /// member as one whose operation owner ended; whether it does.
    async fn marked_within(&self, bound: Duration) -> bool {
        tokio::time::timeout(bound, async {
            while !self.facts().0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok()
    }
}

/// How many records of the end of the reporting member's operation owner
/// the journal holds.
async fn recorded_owner_ends(events: &Arc<dyn MobEventStore>) -> usize {
    events
        .replay_journal()
        .await
        .expect("the journal is read")
        .records
        .iter()
        .filter(|record| {
            matches!(
                &record.kind,
                crate::event::MobJournalRecordKind::MemberOperationOwnerRecorded(recorded)
                    if recorded.agent_identity == reporting()
                        && recorded.record == crate::event::MemberOperationOwnerRecord::OwnerEnded
            )
        })
        .count()
}

/// The runtime's own unregister of the owner's registration, started on a
/// task of its own and held before it tears anything down. Answers the
/// sender that lets it go on.
async fn runtime_close_of_the_owner_held(pair: &ReportingPair) -> tokio::sync::oneshot::Sender<()> {
    let (entered, let_go) = pair.adapter.test_hold_next_unregister_saga();
    tokio::spawn({
        let adapter = Arc::clone(&pair.adapter);
        let session = pair.owner_session.clone();
        async move {
            let _ = adapter.unregister_session(&session).await;
        }
    });
    tokio::time::timeout(STEP, entered)
        .await
        .expect("the runtime's unregister of the owner's registration reaches its hold")
        .expect("the hold's signal stays open");
    let_go
}

/// The owner's registration is being closed by the runtime itself (no verb
/// of the mob), and that close is held before it retires the registry. A
/// release of the owner meets it: it waits for that close to end, and the
/// reporting member is then marked, once, with one record in the journal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_that_meets_a_close_by_the_runtime_waits_for_it_and_marks_once() {
    let (pair, events) = ReportingPair::with_its_journal("closing-by-runtime").await;
    let let_go = runtime_close_of_the_owner_held(&pair).await;
    let held = (pair.admission(), pair.facts());
    let mut releasing = tokio::spawn({
        let handle = pair.handle.clone();
        async move {
            handle
                .release_member_detailed(&AgentIdentity::from(OWNER))
                .await
        }
    });
    // The runtime's close is let go after these 2 s. The release asks again
    // for as long as a member's retire may take, 10 s in a test build: the
    // row's margin is 8 s.
    let early = tokio::time::timeout(Duration::from_secs(2), &mut releasing).await;
    let answered_before_the_other_close_ended = early.is_ok();
    let while_closing = (pair.admission(), pair.facts());
    let _ = let_go.send(());
    let released = match early {
        Ok(joined) => joined.expect("the release's task ends"),
        Err(_) => tokio::time::timeout(STEP, releasing)
            .await
            .expect("the release answers once the other close ended")
            .expect("the release's task ends"),
    };
    let retired = pair.registry_retired().await;
    let after = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let refused = pair.dispatch("work after the two closes").await;
    println!(
        "ALREADY CLOSING BY THE RUNTIME | while the runtime's close is held: registry {}, marked \
         and released {:?} | the release answered before that close ended=\
         {answered_before_the_other_close_ended}; then registry {}, marked and released {:?} | \
         the release answered: {} | the registry retired after the close was let go={retired} | \
         after both: registry {}, marked and released {:?}, records of the owner's end={} | the \
         next dispatch: {refused}",
        held.0,
        held.1,
        while_closing.0,
        while_closing.1,
        answered(&released),
        after.0,
        after.1,
        after.2
    );
    assert_eq!(
        held,
        ("Ok(Open)".to_string(), (false, false)),
        "while the runtime's close is held before its teardown the registry is open and nobody \
         is marked"
    );
    assert_eq!(
        after,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "the reporting member is marked exactly once, with one record, after a release met a \
         close of the owner's registration that was already under way"
    );
    assert!(
        !answered_before_the_other_close_ended,
        "the release waits for the close that is under way"
    );
    assert_eq!(
        answered(&released),
        "Released",
        "the release answers as a close that retired the registry"
    );
    assert_eq!(
        refused, REFUSED_OWNER_ENDED,
        "the reporting member's next dispatch is refused"
    );
}

/// Two releases of one member: the first is held before it retires the
/// registry, the second is sent meanwhile. The second waits behind the
/// first one's close and then finds the member dormant, with nothing to
/// release. The reporting member is marked exactly once, with one record,
/// by the release that closed the registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_releases_of_one_registration_mark_the_reporting_member_once() {
    let (pair, events) = ReportingPair::with_its_journal("closing-twice").await;
    let (entered, let_go) = pair.adapter.test_hold_next_unregister_saga();
    let first = tokio::spawn({
        let handle = pair.handle.clone();
        async move {
            handle
                .release_member_detailed(&AgentIdentity::from(OWNER))
                .await
        }
    });
    tokio::time::timeout(STEP, entered)
        .await
        .expect("the first release's close reaches its hold")
        .expect("the hold's signal stays open");
    let mut second = tokio::spawn({
        let handle = pair.handle.clone();
        async move {
            handle
                .release_member_detailed(&AgentIdentity::from(OWNER))
                .await
        }
    });
    let early = tokio::time::timeout(Duration::from_secs(2), &mut second).await;
    let second_answered_before_the_first_ended = early.is_ok();
    let _ = let_go.send(());
    let first = tokio::time::timeout(STEP, first)
        .await
        .expect("the first release answers")
        .expect("the first release's task ends");
    let second = match early {
        Ok(joined) => joined.expect("the second release's task ends"),
        Err(_) => tokio::time::timeout(STEP, second)
            .await
            .expect("the second release answers once the first ended")
            .expect("the second release's task ends"),
    };
    let after = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    println!(
        "TWO RELEASES OF ONE REGISTRATION | the second answered before the first ended=\
         {second_answered_before_the_first_ended} | the first answered: {} | the second \
         answered: {} | after both: registry {}, marked and released {:?}, records of the \
         owner's end={}",
        answered(&first),
        answered(&second),
        after.0,
        after.1,
        after.2
    );
    assert_eq!(
        after,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "the reporting member is marked exactly once, with one record"
    );
    assert_eq!(
        answered(&first),
        "Released",
        "the first release closed the registration"
    );
    assert!(
        !second_answered_before_the_first_ended,
        "the second release waits behind the close the first one is making"
    );
    assert_eq!(
        answered(&second),
        "NothingToRelease",
        "the second release finds the member dormant: the first one closed its registration"
    );
}

/// The other close does not end within the bound: the release answers that
/// a lifecycle operation is still in progress, and nobody is marked on an
/// open registry. When that close then ends, the reporting member is marked
/// as the mob takes the release the runtime publishes: no dispatch was sent
/// and no release was in flight. A release made again finds nothing to
/// close, and neither it nor a refused dispatch records anything more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_that_meets_a_close_that_does_not_end_answers_pending_and_marks_nobody() {
    let (pair, events) = ReportingPair::with_its_journal("closing-never").await;
    let let_go = runtime_close_of_the_owner_held(&pair).await;
    let asked = std::time::Instant::now();
    let released = tokio::time::timeout(
        STEP,
        pair.handle
            .release_member_detailed(&AgentIdentity::from(OWNER)),
    )
    .await
    .expect("the release answers within the row's step");
    let waited = asked.elapsed();
    let at_the_bound = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let _ = let_go.send(());
    let retired = pair.registry_retired().await;
    let marked_with_no_dispatch = pair.marked_within(Duration::from_secs(5)).await;
    let after_the_close = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let again = pair.close(OwnerClose::Resting).await;
    let after_again = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let dispatch = pair.dispatch("work after the release made again").await;
    let after_the_dispatch = (pair.facts(), recorded_owner_ends(&events).await);
    println!(
        "ALREADY CLOSING PAST THE BOUND | the release answered after {} ms: {} | then registry \
         {}, marked and released {:?}, records of the owner's end={} | the registry retired \
         after the close was let go={retired} | marked with no dispatch=\
         {marked_with_no_dispatch}: registry {}, marked and released {:?}, records={} | the \
         release made again answered: {again} | then registry {}, marked and released {:?}, \
         records={} | the next dispatch: {dispatch} | then marked and released {:?}, records={}",
        waited.as_millis(),
        answered(&released),
        at_the_bound.0,
        at_the_bound.1,
        at_the_bound.2,
        after_the_close.0,
        after_the_close.1,
        after_the_close.2,
        after_again.0,
        after_again.1,
        after_again.2,
        after_the_dispatch.0,
        after_the_dispatch.1
    );
    assert!(
        matches!(released, Err(MobError::LifecycleOperationPending { .. })),
        "the release answers that a lifecycle operation is still in progress: {}",
        answered(&released)
    );
    assert_eq!(
        at_the_bound,
        ("Ok(Open)".to_string(), (false, false), 0),
        "nobody is marked on a registry that is not retired"
    );
    assert!(
        waited >= crate::runtime::provisioner::MEMBER_RETIRE_TOTAL_TIMEOUT,
        "the release waited for the bound of a member's retire"
    );
    assert_eq!(
        after_the_close,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "the reporting member is marked, with one record, when the mob takes the release the \
         runtime publishes at the close's end: no dispatch was sent and no release was in flight"
    );
    assert_eq!(
        again, "NothingToRelease",
        "a release made again after the other close ended finds no registration to close"
    );
    assert_eq!(
        after_again,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "a release that closed nothing records nothing more"
    );
    assert_eq!(
        dispatch, REFUSED_OWNER_ENDED,
        "the reporting member's next dispatch is refused"
    );
    assert_eq!(
        after_the_dispatch,
        ((true, false), 1),
        "a refused dispatch of a marked member records nothing more"
    );
}

// A member whose owner's registration was closed by no verb of its mob.
//
// A close of an owner inside the mob that no verb of the mob made (the
// runtime's own unregister of that session) reaches the mob as the release
// the runtime publishes. The mob marks the members whose live binding holds
// that owner's retired registry when it takes that release: no dispatch and
// no release call is needed. The mark is in the journal, so the member is
// held in a new process too, until its host releases it by name. An owner
// that is no member of the mob publishes nothing the mob takes for a member:
// its reporter is marked where its first dispatch meets the retired
// registry's refusal (the door rows read that), and one that meets no
// dispatch before the mob is loaded in a new process is not marked and is
// served there, reporting to its own session.

/// One piece of the reporting member's own work through `handle`, to its
/// end: "done", or how it was refused.
async fn reporters_work(handle: &MobHandle, text: &str) -> String {
    let admitted = tokio::time::timeout(
        STEP,
        handle.start_work_for_identity_bounded(
            reporting(),
            WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            pair_result_spec(),
        ),
    )
    .await;
    match admitted {
        Err(_) => "not answered".to_string(),
        Ok(Err(MobError::MemberOperationOwnerEnded)) => REFUSED_OWNER_ENDED.to_string(),
        Ok(Err(error)) => format!("refused ({error})"),
        Ok(Ok(turn)) => work_outcome(turn, text).await,
    }
}

/// Wait, no longer than `bound`, until MobMachine holds the reporting member
/// of `loaded` as one whose operation owner ended; whether it does.
async fn seen_marked_within(loaded: &LoadedMob, bound: Duration) -> bool {
    tokio::time::timeout(bound, async {
        while !loaded.seen().starts_with("marked=true") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// The runtime itself unregisters the owner's session; no verb of the mob
/// closes it. The reporting member is marked, with one record, when the mob
/// takes the release the runtime publishes: no dispatch was sent. Its
/// dispatches are then refused and record nothing more, and the release by
/// name lifts the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_owner_the_runtime_closed_is_marked_at_the_published_release() {
    let (pair, events) = ReportingPair::with_its_journal("closed-by-the-runtime").await;
    let before = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let _ = tokio::time::timeout(STEP, pair.adapter.unregister_session(&pair.owner_session))
        .await
        .expect("the runtime's unregister of the owner's registration answers");
    let retired = pair.registry_retired().await;
    let marked_with_no_dispatch = pair.marked_within(Duration::from_secs(5)).await;
    let closed = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let first = pair.dispatch("work after the runtime's close").await;
    let after_the_first = (pair.facts(), recorded_owner_ends(&events).await);
    let second = pair.dispatch("more work after the runtime's close").await;
    let after_the_second = (pair.facts(), recorded_owner_ends(&events).await);
    let release = pair.release_the_reporter().await;
    let after_the_release = (pair.facts(), recorded_owner_ends(&events).await);
    println!(
        "CLOSED BY THE RUNTIME | before the close: registry {}, marked and released {:?}, records \
         of the owner's end={} | the registry retired={retired} | marked with no dispatch=\
         {marked_with_no_dispatch}: registry {}, marked and released {:?}, records={} | the first \
         dispatch: {first} | then marked and released {:?}, records={} | the second dispatch: \
         {second} | then marked and released {:?}, records={} | the release by name: {release} | \
         then marked and released {:?}, records={}",
        before.0,
        before.1,
        before.2,
        closed.0,
        closed.1,
        closed.2,
        after_the_first.0,
        after_the_first.1,
        after_the_second.0,
        after_the_second.1,
        after_the_release.0,
        after_the_release.1
    );
    assert_eq!(
        before,
        ("Ok(Open)".to_string(), (false, false), 0),
        "while the owner stands nobody is marked"
    );
    assert_eq!(
        closed,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "the reporting member is marked, with one record, when the mob takes the release the \
         runtime publishes: no verb of the mob closed the owner and no dispatch was sent"
    );
    assert_eq!(
        first, REFUSED_OWNER_ENDED,
        "the first dispatch after the close is refused"
    );
    assert_eq!(
        after_the_first,
        ((true, false), 1),
        "a refused dispatch of a marked member records nothing more"
    );
    assert_eq!(second, REFUSED_OWNER_ENDED, "a second dispatch is refused");
    assert_eq!(
        after_the_second,
        ((true, false), 1),
        "a second refused dispatch records nothing more"
    );
    assert_eq!(
        after_the_release,
        ((false, true), 1),
        "the release by name lifts the hold"
    );
}

/// The runtime unregisters the owner's session and the reporting member
/// meets no dispatch. The mark the mob wrote at the published release is in
/// its journal: after a load in a new process the member is held and its
/// dispatch is refused; the release by name lifts the hold and its next
/// dispatch is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_marked_at_the_published_release_is_held_in_a_new_process_until_released_by_name()
{
    let mut loaded = LoadedMob::new("closed-then-loaded").await;
    let adapter = loaded.mob._service.enable_runtime_adapter();
    let owner_session = loaded
        .mob
        .handle
        .resolve_bridge_session_id(&AgentIdentity::from(OWNER))
        .await
        .expect("the owner is session-backed");
    let owner_registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry> = adapter
        .ops_lifecycle_registry(&owner_session)
        .await
        .expect("the runtime holds the registry of the owner's registration");
    let _ = tokio::time::timeout(STEP, adapter.unregister_session(&owner_session))
        .await
        .expect("the runtime's unregister of the owner's registration answers");
    let marked_with_no_dispatch = seen_marked_within(&loaded, Duration::from_secs(5)).await;
    let closed = (
        format!("{:?}", owner_registry.owner_admission()),
        loaded.seen(),
    );
    let load = loaded.load_again(LoadAgain::NewProcess).await;
    let after_the_load = loaded.seen();
    loaded.mob._service.set_return_exact_run_result(true);
    let (held, release, after_the_release, served) = if load == "ok" {
        let held = reporters_work(&loaded.mob.handle, "work after the load").await;
        let release = loaded.release_by_name().await;
        let after_the_release = loaded.seen();
        let served = reporters_work(&loaded.mob.handle, "work after the release").await;
        (held, release, after_the_release, served)
    } else {
        (
            "not asked".to_string(),
            "not asked".to_string(),
            "not read".to_string(),
            "not asked".to_string(),
        )
    };
    println!(
        "CLOSED BY THE RUNTIME, THEN A NEW PROCESS | marked with no dispatch=\
         {marked_with_no_dispatch}: registry {}, {} | the load: {load} | after the load: \
         {after_the_load} | the first dispatch: {held} | the release by name: {release} | then: \
         {after_the_release} | the next dispatch: {served}",
        closed.0, closed.1
    );
    assert_eq!(closed.0, "Ok(Retired)", "the close retired the registry");
    assert!(
        closed.1.starts_with("marked=true released=false"),
        "the reporting member is marked when the mob takes the published release: {}",
        closed.1
    );
    assert_eq!(load, "ok", "the load answers");
    assert!(
        after_the_load.starts_with("marked=true released=false phase=Some(Dormant)"),
        "the mark is read from the journal in the new process, and the load builds nothing for \
         the held member: {after_the_load}"
    );
    assert_eq!(
        held, REFUSED_OWNER_ENDED,
        "the held member's dispatch in the new process is refused"
    );
    assert_eq!(release, "Released", "the release by name answers");
    assert!(
        after_the_release.starts_with("marked=false released=true"),
        "the release by name lifts the hold: {after_the_release}"
    );
    assert_eq!(
        served, "done",
        "the released member's next dispatch is served"
    );
}

/// The same with an owner that is no member of the mob: its end publishes
/// nothing the mob takes for a member, and the reporting member meets no
/// dispatch. Nobody is marked; the load in a new process binds the member
/// under its own session, and its first dispatch is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_of_an_outside_owner_that_met_no_dispatch_before_a_new_process_is_served_there() {
    let keys = tempfile::tempdir().expect("a comms identity root");
    let storage = MobStorage::in_memory();
    let service = Arc::new(MockSessionService::new());
    let adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(
        OwnedMob::definition("outside-closed-then-loaded"),
        storage.clone(),
    )
    .with_session_service(service.clone())
    .with_member_comms_identity_root(keys.path())
    .create()
    .await
    .expect("the mob is created");
    service.set_return_exact_run_result(true);
    let context = handle
        .create_generated_ops_owner_context_for_test()
        .await
        .expect("a session that is no member of the mob, with its operation registry");
    let outside_session = context.owner_bridge_session_id.clone();
    let outside_registry = Arc::clone(&context.ops_registry);
    let mut spec = SpawnMemberSpec::new("worker", REPORTING);
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    tokio::time::timeout(
        STEP,
        handle.spawn_spec_with_generated_owner_context(spec, outside_session.clone()),
    )
    .await
    .expect("the spawn under the outside session answers")
    .expect("the reporting member is placed under the outside session");
    let mut loaded = LoadedMob {
        keys,
        storage,
        mob: OwnedMob {
            handle,
            _service: service,
        },
    };
    let _ = tokio::time::timeout(STEP, adapter.unregister_session(&outside_session))
        .await
        .expect("the outside session's unregister answers");
    let marked_with_no_dispatch = seen_marked_within(&loaded, Duration::from_secs(2)).await;
    let closed = (
        format!("{:?}", outside_registry.owner_admission()),
        loaded.seen(),
    );
    let load = loaded.load_again(LoadAgain::NewProcess).await;
    let after_the_load = loaded.seen();
    loaded.mob._service.set_return_exact_run_result(true);
    let dispatch = if load == "ok" {
        reporters_work(&loaded.mob.handle, "work after the load").await
    } else {
        "not asked".to_string()
    };
    let after_the_dispatch = loaded.seen();
    println!(
        "AN OUTSIDE OWNER CLOSED, THEN A NEW PROCESS | marked with no dispatch=\
         {marked_with_no_dispatch}: registry {}, {} | the load: {load} | after the load: \
         {after_the_load} | the first dispatch: {dispatch} | then: {after_the_dispatch}",
        closed.0, closed.1
    );
    assert_eq!(closed.0, "Ok(Retired)", "the close retired the registry");
    assert!(
        !marked_with_no_dispatch && closed.1.starts_with("marked=false released=false"),
        "the end of an owner outside the mob marks nobody when it happens: {}",
        closed.1
    );
    assert_eq!(load, "ok", "the load answers");
    assert!(
        after_the_load.starts_with("marked=false released=false"),
        "the load marks nobody: {after_the_load}"
    );
    assert_eq!(
        dispatch, "done",
        "the member's first dispatch in the new process is served"
    );
    assert!(
        after_the_dispatch.starts_with("marked=false released=false"),
        "the served dispatch marks nobody: {after_the_dispatch}"
    );
}

// The mark a refused dispatch asks the actor for, asked where none is due.

/// Ask the mob's actor, as the admission task of a refused dispatch does,
/// to mark the reporting member; whether the actor answered.
async fn ask_the_actor_to_mark_the_reporter(handle: &MobHandle) -> bool {
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    handle
        .command_tx
        .send(super::super::scope_gate::RoutedMobCommand::internal(
            MobCommand::MarkMemberRefusedByEndedOwner {
                agent_identity: reporting(),
                reply_tx,
            },
        ))
        .await
        .expect("the actor takes the command");
    tokio::time::timeout(STEP, reply_rx)
        .await
        .expect("the actor answers within the row's step")
        .is_ok()
}

/// The actor marks on that ask only a member whose binding holds a retired
/// registry and that is not marked yet: asked while the owner stands it
/// marks nobody; asked for a member a verb of the mob already marked it
/// records nothing more; asked for a member its host released it leaves
/// the release standing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_mark_asked_for_at_a_refused_dispatch_is_recorded_once_and_only_on_a_retired_owner() {
    let (pair, events) = ReportingPair::with_its_journal("asked-where-none-is-due").await;
    let answered_while_open = ask_the_actor_to_mark_the_reporter(&pair.handle).await;
    let while_open = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let rested = pair.close(OwnerClose::Resting).await;
    let marked_by_the_verb = (
        pair.admission(),
        pair.facts(),
        recorded_owner_ends(&events).await,
    );
    let answered_when_marked = ask_the_actor_to_mark_the_reporter(&pair.handle).await;
    let asked_when_marked = (pair.facts(), recorded_owner_ends(&events).await);
    let release = pair.release_the_reporter().await;
    let answered_when_released = ask_the_actor_to_mark_the_reporter(&pair.handle).await;
    let asked_when_released = (pair.facts(), recorded_owner_ends(&events).await);
    println!(
        "THE MARK ASKED WHERE NONE IS DUE | while the owner stands: answered=\
         {answered_while_open}, registry {}, marked and released {:?}, records of the owner's \
         end={} | the owner put to rest: {rested}; registry {}, marked and released {:?}, \
         records={} | asked for the marked member: answered={answered_when_marked}, marked and \
         released {:?}, records={} | the release by name: {release} | asked for the released \
         member: answered={answered_when_released}, marked and released {:?}, records={}",
        while_open.0,
        while_open.1,
        while_open.2,
        marked_by_the_verb.0,
        marked_by_the_verb.1,
        marked_by_the_verb.2,
        asked_when_marked.0,
        asked_when_marked.1,
        asked_when_released.0,
        asked_when_released.1
    );
    assert!(
        answered_while_open && answered_when_marked && answered_when_released,
        "the actor answers every ask"
    );
    assert_eq!(
        while_open,
        ("Ok(Open)".to_string(), (false, false), 0),
        "a member whose owner stands is not marked"
    );
    assert_eq!(
        marked_by_the_verb,
        ("Ok(Retired)".to_string(), (true, false), 1),
        "the verb of the mob that closed the owner marked the member, with one record"
    );
    assert_eq!(
        asked_when_marked,
        ((true, false), 1),
        "a member already marked is not recorded again"
    );
    assert_eq!(
        asked_when_released,
        ((false, true), 1),
        "a member its host released is not marked again"
    );
}

// An ordinary shutdown of the mob.
//
// A shutdown unregisters every member's session, and the runtime publishes
// the release of each registration while the mob's actor still takes
// commands. No member is marked for those releases: the mob is not ending
// its members, it is ending itself, and the next load serves a member that
// reports to another member's session as it did before the shutdown.

/// The mob is shut down in the ordinary way with the owner standing, and
/// loaded again in a new process. With `idle_close_first` the host first
/// closes the idle mob's admission and then shuts it down, the order of an
/// ordinary unload: the shutdown is then not the reason admission closed
/// for. The reporting member is not marked by the shutdown (the journal
/// holds no record of its owner's end), it is not marked after the load,
/// and its first dispatch there is served.
async fn shut_down_with_the_owner_standing_then_loaded(
    label: &str,
    row: &str,
    idle_close_first: bool,
) {
    let keys = tempfile::tempdir().expect("a comms identity root");
    let events: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
    let storage = MobStorage::with_events(Arc::clone(&events));
    let service = Arc::new(MockSessionService::new());
    let adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(OwnedMob::definition(label), storage.clone())
        .with_session_service(service.clone())
        .with_member_comms_identity_root(keys.path())
        .create()
        .await
        .expect("the mob is created");
    let mob = if idle_close_first {
        // Both members are turn-driven: no autonomous kickoff is owed.
        let pair = ReportingPair::placed(handle, service, adapter).await;
        OwnedMob {
            handle: pair.handle,
            _service: pair.service,
        }
    } else {
        OwnedMob::populated(handle, service).await
    };
    let before = (mob.facts(), recorded_owner_ends(&events).await);
    let idle_close = if idle_close_first {
        tokio::time::timeout(STEP, async {
            loop {
                match mob
                    .handle
                    .close_if_idle()
                    .await
                    .expect("idle close answers")
                {
                    crate::CloseIfIdleOutcome::Closed => break,
                    crate::CloseIfIdleOutcome::Busy(_) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    other => panic!("expected a fresh idle close, got {other:?}"),
                }
            }
        })
        .await
        .expect("the reporting pair goes idle and the close takes effect before shutdown");
        "Closed".to_string()
    } else {
        "not asked".to_string()
    };
    let shutdown = tokio::time::timeout(STEP, mob.handle.shutdown())
        .await
        .expect("the shutdown answers")
        .map_or_else(|error| format!("failed ({error})"), |()| "ok".to_string());
    let records_after_the_shutdown = recorded_owner_ends(&events).await;
    let restarted = Arc::new(mob._service.cold_restart_preserving_durable_state().await);
    let _ = restarted.enable_runtime_adapter();
    restarted.set_return_exact_run_result(true);
    let loaded = tokio::time::timeout(
        STEP,
        Box::pin(
            MobBuilder::for_resume(storage.clone())
                .with_session_service(restarted.clone())
                .with_member_comms_identity_root(keys.path())
                .notify_orchestrator_on_resume(false)
                .resume(),
        ),
    )
    .await;
    let (load, after_the_load, dispatch, after_the_dispatch) = match loaded {
        Ok(Ok(handle)) => {
            let mob = OwnedMob {
                handle,
                _service: restarted,
            };
            let after_the_load = mob.facts();
            let dispatch = reporters_work(&mob.handle, "work after the load").await;
            let after_the_dispatch = mob.facts();
            (
                "ok".to_string(),
                format!("{after_the_load:?}"),
                dispatch,
                format!("{after_the_dispatch:?}"),
            )
        }
        Ok(Err(error)) => (
            format!("failed ({error})"),
            "not read".to_string(),
            "not asked".to_string(),
            "not read".to_string(),
        ),
        Err(_) => (
            "not answered".to_string(),
            "not read".to_string(),
            "not asked".to_string(),
            "not read".to_string(),
        ),
    };
    let records_at_the_end = recorded_owner_ends(&events).await;
    println!(
        "{row} | before the shutdown: marked and released {:?}, records of the owner's end={} | \
         the idle close: {idle_close} | the shutdown: {shutdown} | records after it=\
         {records_after_the_shutdown} | the load: {load} | after the load: marked and released \
         {after_the_load} | the first dispatch: {dispatch} | then marked and released \
         {after_the_dispatch}, records={records_at_the_end}",
        before.0, before.1
    );
    assert_eq!(
        before,
        ((false, false), 0),
        "while the owner stands nobody is marked"
    );
    if idle_close_first {
        assert_eq!(
            idle_close, "Closed",
            "the idle mob's admission is closed before the shutdown"
        );
    }
    assert_eq!(shutdown, "ok", "the shutdown answers");
    assert_eq!(
        records_after_the_shutdown, 0,
        "an ordinary shutdown records no end of an operation owner"
    );
    assert_eq!(load, "ok", "the load answers");
    assert_eq!(
        after_the_load, "(false, false)",
        "the reporting member is not marked after the load"
    );
    assert_eq!(
        dispatch, "done",
        "the member's first dispatch after the load is served"
    );
    assert_eq!(
        (after_the_dispatch.as_str(), records_at_the_end),
        ("(false, false)", 0),
        "the served dispatch marks nobody"
    );
}

/// An ordinary shutdown of a mob whose admission is open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ordinary_shutdown_marks_no_reporting_member_and_the_next_load_serves_it() {
    shut_down_with_the_owner_standing_then_loaded(
        "shut-down-then-loaded",
        "AN ORDINARY SHUTDOWN, THEN A NEW PROCESS",
        false,
    )
    .await;
}

/// The order of an ordinary unload by a host: an idle close, then the
/// shutdown. Admission is closed for the idle close, and the shutdown's
/// releases still mark nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_idle_close_then_a_shutdown_marks_no_reporting_member_and_the_next_load_serves_it() {
    shut_down_with_the_owner_standing_then_loaded(
        "idle-closed-then-shut-down",
        "AN IDLE CLOSE, THEN A SHUTDOWN, THEN A NEW PROCESS",
        true,
    )
    .await;
}
