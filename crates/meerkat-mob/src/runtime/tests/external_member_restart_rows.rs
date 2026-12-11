//! An external member through a stop and a start of its mob.
//!
//! An external member is bound to a backend peer and to no local session.
//! It is spawned under a session its host generates for the spawn, and that
//! session owns the member's operation. At a start, a mob that has an owner
//! restores an external member's operation under the mob's owner, and a mob
//! without one restores none. These rows hold what the member is after its
//! mob started again: cold, in one process, and in one process after a cold
//! start; in a mob without an owner, in a mob created for the session the
//! member is spawned under, and in a mob created for another session.
//!
//! A mob its host created has no owner until the host binds one
//! (`MobHandle::ensure_owner_bridge_session`). From that bind on the mob
//! restores its external members as a mob with an owner does. The last rows
//! hold a member whose mob took its owner after the member's spawn, and one
//! whose mob took it after a cold start.

use super::*;

fn session_service() -> Arc<MockSessionService> {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service
}

/// How a mob with an external member came by its owner at its creation.
#[derive(Clone, Copy, Debug)]
enum MobOwner {
    /// Its host created the mob and bound no owner.
    None,
    /// The mob was created for the session its external member is spawned
    /// under: the member's operation and the mob have one owner.
    TheSpawnOwner,
    /// The mob was created for one session, and its external member is
    /// spawned under another: the member's operation is owned by a session
    /// that is not the mob's owner.
    AnotherSession,
}

/// How the mob is started again.
#[derive(Clone, Copy, Debug)]
enum Restart {
    /// The mob's actor ends as a process does, and the mob is started from
    /// its store.
    Cold,
    /// The mob is stopped and resumed by the actor that runs it, twice.
    StopAndResume,
    /// A cold start, and then two stops and resumes by the actor the cold
    /// start made.
    ColdThenStopAndResume,
}

impl Restart {
    /// The steps of this restart, in their order.
    fn steps(self) -> &'static [Step] {
        match self {
            Self::Cold => &[Step::ColdStart],
            Self::StopAndResume => &[Step::StopAndResumeTwice],
            Self::ColdThenStopAndResume => &[Step::ColdStart, Step::StopAndResumeTwice],
        }
    }
}

/// One thing that happens to a mob after its external member's spawn.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// The host binds the session the member was spawned under as the owner
    /// of a mob that has none.
    BindTheSpawnOwner,
    /// The host binds another session as the owner of a mob that has none:
    /// what the shared host bind offers, a session it mints.
    BindAnotherOwner,
    /// The mob's actor ends as a process does, and the mob is started from
    /// its store.
    ColdStart,
    /// The mob is stopped and resumed by the actor that runs it, twice.
    StopAndResumeTwice,
}

/// What a mob's external member is after the mob started again.
#[derive(Debug, PartialEq, Eq)]
struct ExternalMemberAfterRestart {
    /// The answer of the start: of the cold start, and of the first resume
    /// that failed where the mob was stopped and resumed.
    start: Result<(), String>,
    /// The member is on the roster with the peer it was spawned with and no
    /// local session.
    stands: bool,
    /// The number of members whose restore MobMachine holds as failed.
    restore_failures: usize,
    /// The answer of the member's retirement after the start.
    retire: Result<(), String>,
}

impl ExternalMemberAfterRestart {
    /// The member came through the start, and the mob retires it.
    fn sound() -> Self {
        Self {
            start: Ok(()),
            stands: true,
            restore_failures: 0,
            retire: Ok(()),
        }
    }

    /// The mob did not get as far as the read of its member: `step` failed
    /// with `error`.
    fn ended_at(step: &str, error: &MobError) -> Self {
        Self {
            start: Err(format!("{step}: {error}")),
            stands: false,
            restore_failures: 0,
            retire: Err(format!("not reached: {step} failed")),
        }
    }
}

/// The peer and the address of a member that is bound to a backend peer and
/// to no local session.
fn backend_peer_of(member_ref: &MemberRef) -> Option<(String, String)> {
    match member_ref {
        MemberRef::BackendPeer {
            peer_id,
            address,
            session_id: None,
            ..
        } => Some((peer_id.to_string(), address.to_string())),
        _ => None,
    }
}

/// Stop the mob and resume it on the handle that runs it, twice: the answer
/// of the first resume that fails, or `Ok` when both succeed. The second
/// round resumes a member whose binding the first resume already restored.
async fn stop_and_resume_twice(handle: &MobHandle) -> Result<(), String> {
    for _round in 0..2 {
        handle.stop().await.expect("stop the mob");
        handle.resume().await.map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The host binds `offered` as the owner of a mob that has none. The mob
/// answers the session it was offered.
async fn bind_owner(handle: &MobHandle, offered: SessionId) -> Result<(), MobError> {
    let bound = handle.ensure_owner_bridge_session(offered.clone()).await?;
    assert_eq!(
        bound, offered,
        "a mob without an owner takes the session its host offers"
    );
    Ok(())
}

/// Seat an external member in a mob that came by its owner as `owner` says,
/// start the mob again as `restart` says, and read what the member is then.
async fn external_member_after(owner: MobOwner, restart: Restart) -> ExternalMemberAfterRestart {
    external_member_through(owner, restart.steps()).await
}

/// Seat an external member in a mob created as `owner` says, take the mob
/// through `steps` in their order, and read what the member is then.
///
/// An external member is spawned under a session its host generates for the
/// spawn (the one spawn path of an externally bound member), and that
/// session owns the member's operation. A mob that has an owner restores an
/// external member's operation under the mob's owner; one without restores
/// none.
async fn external_member_through(owner: MobOwner, steps: &[Step]) -> ExternalMemberAfterRestart {
    let _serial = lock_real_comms_tests();
    let definition = with_unique_mob_id(
        sample_definition_with_external_backend(),
        "external-member-restart",
    );
    let mob_id = definition.id.clone();
    let storage = MobStorage::in_memory();
    let events = storage.events.clone();
    let runtime_metadata = storage.runtime_metadata.clone();
    let service = session_service();
    let spawn_owner = SessionId::new();
    let builder = MobBuilder::new(definition, storage).with_session_service(service.clone());
    let builder = match owner {
        MobOwner::None => builder,
        MobOwner::TheSpawnOwner => {
            builder.with_owner_bridge_session_create_authority(spawn_owner.clone(), false, false)
        }
        MobOwner::AnotherSession => {
            builder.with_owner_bridge_session_create_authority(SessionId::new(), false, false)
        }
    };
    let mut handle = builder.create().await.expect("create the mob");
    let member = AgentIdentity::from("w-ext");
    let external =
        spawn_live_external_peer(&test_comms_name_for(&mob_id, "worker", member.as_str())).await;
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.binding = Some(external.binding());
    if let Err(error) = handle
        .spawn_spec_receipt_with_generated_owner_context(spec, spawn_owner.clone())
        .await
    {
        return ExternalMemberAfterRestart::ended_at("the member's spawn", &error);
    }
    let spawned = handle
        .get_member(&member)
        .await
        .expect("read the external member")
        .and_then(|entry| backend_peer_of(&entry.member_ref))
        .expect("the external member is bound to its backend peer");
    let mut start = Ok(());
    for step in steps {
        match step {
            Step::BindTheSpawnOwner => {
                if let Err(error) = bind_owner(&handle, spawn_owner.clone()).await {
                    return ExternalMemberAfterRestart::ended_at("the owner's bind", &error);
                }
            }
            Step::BindAnotherOwner => {
                if let Err(error) = bind_owner(&handle, SessionId::new()).await {
                    return ExternalMemberAfterRestart::ended_at("the owner's bind", &error);
                }
            }
            Step::ColdStart => {
                crash_stop_and_release_routes(handle).await;
                handle = match MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
                    events.clone(),
                    runtime_metadata.clone(),
                ))
                .with_session_service(service.clone())
                .notify_orchestrator_on_resume(false)
                .resume()
                .await
                {
                    Ok(resumed) => resumed,
                    Err(error) => {
                        return ExternalMemberAfterRestart::ended_at("the cold start", &error);
                    }
                };
            }
            Step::StopAndResumeTwice => {
                start = stop_and_resume_twice(&handle).await;
                if start.is_err() {
                    break;
                }
            }
        }
    }
    let stands = handle
        .get_member(&member)
        .await
        .expect("read the external member after the start")
        .and_then(|entry| backend_peer_of(&entry.member_ref))
        .is_some_and(|peer| peer == spawned);
    let restore_failures = handle
        .query_machine_state()
        .await
        .expect("query machine state")
        .member_restore_failures
        .len();
    let retire = handle
        .retire(member.clone())
        .await
        .map_err(|error| error.to_string());
    let _ = handle.shutdown().await;
    ExternalMemberAfterRestart {
        start,
        stands,
        restore_failures,
        retire,
    }
}

/// Control: an external member of a mob without an owner comes through a
/// cold start. The mob restores no operation for it.
#[tokio::test]
async fn an_external_member_of_a_mob_without_an_owner_comes_through_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::None, Restart::Cold).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// Control: the same through two stops and resumes in one process.
#[tokio::test]
async fn an_external_member_of_a_mob_without_an_owner_comes_through_a_stop_and_resume() {
    assert_eq!(
        external_member_after(MobOwner::None, Restart::StopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// Control: the same through two stops and resumes after a cold start.
#[tokio::test]
async fn an_external_member_of_a_mob_without_an_owner_resumes_after_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::None, Restart::ColdThenStopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// Control: an external member spawned under its mob's owner comes through
/// a cold start. The mob restores the member's operation under its owner.
#[tokio::test]
async fn an_external_member_spawned_under_its_mobs_owner_comes_through_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::TheSpawnOwner, Restart::Cold).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes in one process. The binding the
/// member's spawn reserved is live there, and a resume keeps it: binding
/// the member's operation again was refused, and the resume answered that
/// refusal.
#[tokio::test]
async fn an_external_member_spawned_under_its_mobs_owner_comes_through_a_stop_and_resume() {
    assert_eq!(
        external_member_after(MobOwner::TheSpawnOwner, Restart::StopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// Control: the same through two stops and resumes after a cold start. The
/// cold start bound the member's operation under the mob's owner, and each
/// resume finds that binding and binds it again as it is.
#[tokio::test]
async fn an_external_member_spawned_under_its_mobs_owner_resumes_after_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::TheSpawnOwner, Restart::ColdThenStopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// An external member spawned under another session than its mob's owner:
/// its operation is owned by a session that is not the mob's. A cold start
/// binds the member's operation under the mob's owner.
#[tokio::test]
async fn an_external_member_spawned_under_another_session_comes_through_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::AnotherSession, Restart::Cold).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes in one process: a resume keeps
/// the binding the member's spawn reserved, under the session that owns the
/// member's operation, and does not move it to the mob's owner.
#[tokio::test]
async fn an_external_member_spawned_under_another_session_comes_through_a_stop_and_resume() {
    assert_eq!(
        external_member_after(MobOwner::AnotherSession, Restart::StopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes after a cold start.
#[tokio::test]
async fn an_external_member_spawned_under_another_session_resumes_after_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::AnotherSession, Restart::ColdThenStopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// A mob that had an external member before its host bound an owner: from
/// the bind on, the member's restore is that of a mob with an owner. With
/// the session the member was spawned under as the owner, the member comes
/// through a cold start.
#[tokio::test]
async fn an_external_member_comes_through_a_cold_start_once_its_mob_took_its_spawn_owner() {
    let steps = [Step::BindTheSpawnOwner, Step::ColdStart];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes in one process. The binding the
/// member's spawn reserved is live there, under the session the mob took
/// for its owner.
#[tokio::test]
async fn an_external_member_comes_through_a_stop_and_resume_once_its_mob_took_its_spawn_owner() {
    let steps = [Step::BindTheSpawnOwner, Step::StopAndResumeTwice];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes after a cold start.
#[tokio::test]
async fn an_external_member_resumes_after_a_cold_start_once_its_mob_took_its_spawn_owner() {
    let steps = [
        Step::BindTheSpawnOwner,
        Step::ColdStart,
        Step::StopAndResumeTwice,
    ];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// With another session as the owner (what the shared host bind offers: a
/// session it mints), the member comes through a cold start. Its operation
/// was registered under the session it was spawned under, and the cold
/// start binds it under the mob's owner.
#[tokio::test]
async fn an_external_member_comes_through_a_cold_start_once_its_mob_took_another_owner() {
    let steps = [Step::BindAnotherOwner, Step::ColdStart];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes in one process: a resume keeps
/// the binding the member's spawn reserved, under the session the member
/// was spawned under, and does not move it to the owner the mob took.
#[tokio::test]
async fn an_external_member_comes_through_a_stop_and_resume_once_its_mob_took_another_owner() {
    let steps = [Step::BindAnotherOwner, Step::StopAndResumeTwice];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through two stops and resumes after a cold start.
#[tokio::test]
async fn an_external_member_resumes_after_a_cold_start_once_its_mob_took_another_owner() {
    let steps = [
        Step::BindAnotherOwner,
        Step::ColdStart,
        Step::StopAndResumeTwice,
    ];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// A mob without an owner is started cold, and only then does its host bind
/// an owner. The cold start restored no operation for the member, so the
/// first resume after the bind finds the member without a binding and binds
/// its operation under the mob's owner, as a start does; the second resume
/// finds that binding and binds it again as it is.
#[tokio::test]
async fn an_external_member_resumes_in_a_mob_that_took_its_owner_after_a_cold_start() {
    let steps = [
        Step::ColdStart,
        Step::BindAnotherOwner,
        Step::StopAndResumeTwice,
    ];
    assert_eq!(
        external_member_through(MobOwner::None, &steps).await,
        ExternalMemberAfterRestart::sound()
    );
}
