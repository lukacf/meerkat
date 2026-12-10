//! An external member through a stop and a start of its mob.
//!
//! An external member is bound to a backend peer and to no local session.
//! It is spawned under a session its host generates for the spawn, and that
//! session owns the member's operation. At a start, a mob that has an owner
//! restores an external member's operation under the mob's owner, and a mob
//! without one restores none. These rows hold what the member is after its
//! mob started again, cold and in one process: in a mob without an owner and
//! in a mob created for its owner.

use super::*;

fn session_service() -> Arc<MockSessionService> {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service
}

/// How a mob with an external member came by its owner.
#[derive(Clone, Copy, Debug)]
enum MobOwner {
    /// Its host created the mob and bound no owner.
    None,
    /// The mob was created for the session its external member is spawned
    /// under.
    AtCreation,
}

/// How the mob is started again.
#[derive(Clone, Copy, Debug)]
enum Restart {
    /// The mob's actor ends as a process does, and the mob is started from
    /// its store.
    Cold,
    /// The mob is stopped and resumed by the actor that runs it.
    StopAndResume,
}

/// What a mob's external member is after the mob started again.
#[derive(Debug, PartialEq, Eq)]
struct ExternalMemberAfterRestart {
    /// The answer of the start.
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

/// Seat an external member in a mob that came by its owner as `owner` says,
/// start the mob again as `restart` says, and read what the member is then.
///
/// An external member is spawned under a session its host generates for the
/// spawn (the one spawn path of an externally bound member), and that
/// session owns the member's operation. A mob that has an owner restores an
/// external member's operation under the mob's owner; one without restores
/// none.
async fn external_member_after(owner: MobOwner, restart: Restart) -> ExternalMemberAfterRestart {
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
        MobOwner::AtCreation => {
            builder.with_owner_bridge_session_create_authority(spawn_owner.clone(), false, false)
        }
        MobOwner::None => builder,
    };
    let handle = builder.create().await.expect("create the mob");
    let member = AgentIdentity::from("w-ext");
    let external =
        spawn_live_external_peer(&test_comms_name_for(&mob_id, "worker", member.as_str())).await;
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.binding = Some(external.binding());
    handle
        .spawn_spec_receipt_with_generated_owner_context(spec, spawn_owner.clone())
        .await
        .expect("spawn the external member under the session generated for it");
    let spawned = handle
        .get_member(&member)
        .await
        .expect("read the external member")
        .and_then(|entry| backend_peer_of(&entry.member_ref))
        .expect("the external member is bound to its backend peer");
    let (handle, start) = match restart {
        Restart::Cold => {
            crash_stop_and_release_routes(handle).await;
            match MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
                events,
                runtime_metadata,
            ))
            .with_session_service(service)
            .notify_orchestrator_on_resume(false)
            .resume()
            .await
            {
                Ok(resumed) => (resumed, Ok(())),
                Err(error) => {
                    return ExternalMemberAfterRestart {
                        start: Err(error.to_string()),
                        stands: false,
                        restore_failures: 0,
                        retire: Err("the mob did not start".to_string()),
                    };
                }
            }
        }
        Restart::StopAndResume => {
            handle.stop().await.expect("stop the mob");
            let start = handle.resume().await.map_err(|error| error.to_string());
            (handle, start)
        }
    };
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

/// Control: the same through a stop and a resume in one process.
#[tokio::test]
async fn an_external_member_of_a_mob_without_an_owner_comes_through_a_stop_and_resume() {
    assert_eq!(
        external_member_after(MobOwner::None, Restart::StopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// Control: an external member of a mob created for its owner comes through
/// a cold start. The mob restores the member's operation under its owner.
#[tokio::test]
async fn an_external_member_of_a_mob_created_for_its_owner_comes_through_a_cold_start() {
    assert_eq!(
        external_member_after(MobOwner::AtCreation, Restart::Cold).await,
        ExternalMemberAfterRestart::sound()
    );
}

/// The same through a stop and a resume in one process. The binding the
/// member's spawn reserved is live there, and the resume keeps it: binding
/// the member's operation again was refused, and the resume answered that
/// refusal.
#[tokio::test]
async fn an_external_member_of_a_mob_created_for_its_owner_comes_through_a_stop_and_resume() {
    assert_eq!(
        external_member_after(MobOwner::AtCreation, Restart::StopAndResume).await,
        ExternalMemberAfterRestart::sound()
    );
}
