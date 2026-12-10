//! The owner of a mob's placed members' operations, bound by the host on a
//! mob that has none ([`MobHandle::ensure_owner_bridge_session`]).
//!
//! A mob its host created has no owner bridge session, and MobMachine admits
//! no placement without one. The host gives the mob one: a session it
//! offers. The binding is MobMachine's, it is written to the mob's journal
//! and comes back at a resume, a mob that has an owner keeps it, and the
//! binding makes nobody the mob's owner.

use super::*;
use crate::runtime::OwnerBridgeSessionLifecycleAuthority;
use crate::store::InMemoryMobRuntimeMetadataStore;

fn definition_for_anchor_row(name: &str) -> MobDefinition {
    let mut definition = sample_definition();
    definition.id = MobId::from(format!("owner-anchor-{name}-{}", Uuid::new_v4()));
    definition
}

fn session_service() -> Arc<MockSessionService> {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service
}

/// The binding the host's verb writes for `owner`: no cleanup at the owner's
/// archive, and no delegation mob.
fn anchor_of(owner: &SessionId) -> OwnerBridgeSessionLifecycleAuthority {
    OwnerBridgeSessionLifecycleAuthority {
        bridge_session_id: owner.clone(),
        destroy_on_owner_archive: false,
        implicit_delegation_mob: false,
    }
}

/// The owner bindings in the storage's journal, in the journal's order.
async fn owner_bindings(storage: &MobStorage) -> Vec<SessionId> {
    storage
        .events
        .replay_all()
        .await
        .expect("event replay")
        .into_iter()
        .filter_map(|event| match event.kind {
            MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id, ..
            } => Some(bridge_session_id),
            _ => None,
        })
        .collect()
}

/// A mob its host created takes the session the host offers as the owner of
/// its placed members' operations, on SQLite and in memory: the call answers
/// that session, MobMachine holds it, and the journal holds one binding. A
/// second offer changes nothing: the first owner stands and is answered.
#[tokio::test]
async fn a_mob_its_host_created_takes_the_owner_the_host_offers() {
    let directory = tempfile::tempdir().expect("anchor fixture");
    let storages = [
        (
            "on SQLite",
            MobStorage::persistent(directory.path().join("mob.sqlite3"))
                .expect("durable mob store"),
        ),
        ("in memory", MobStorage::in_memory()),
    ];
    for (store, storage) in storages {
        let mob = MobBuilder::new(definition_for_anchor_row("offered"), storage.clone())
            .with_session_service(session_service())
            .create()
            .await
            .unwrap_or_else(|error| panic!("the create succeeds {store}: {error}"));
        assert_eq!(
            mob.owner_bridge_session_lifecycle_authority(),
            None,
            "a mob its host created has no owner {store}"
        );

        let offered = SessionId::new();
        let bound = mob
            .ensure_owner_bridge_session(offered.clone())
            .await
            .unwrap_or_else(|error| panic!("the mob takes the offered owner {store}: {error}"));
        assert_eq!(
            bound, offered,
            "the call answers the owner it bound {store}"
        );
        assert_eq!(
            mob.owner_bridge_session_lifecycle_authority(),
            Some(anchor_of(&offered)),
            "MobMachine holds the offered owner, with no cleanup owed {store}"
        );
        assert_eq!(
            owner_bindings(&storage).await,
            vec![offered.clone()],
            "the journal holds the binding {store}"
        );
        assert_eq!(
            storage
                .owner_bridge_binding()
                .await
                .expect("stored owner binding"),
            Some(anchor_of(&offered)),
            "the stored owner binding {store}"
        );

        let again = mob
            .ensure_owner_bridge_session(SessionId::new())
            .await
            .unwrap_or_else(|error| panic!("a second offer is answered {store}: {error}"));
        assert_eq!(again, offered, "the first owner stands {store}");
        assert_eq!(
            owner_bindings(&storage).await,
            vec![offered.clone()],
            "a second offer writes nothing {store}"
        );
        mob.shutdown().await.expect("shutdown the mob");
    }
}

/// A mob created for a session keeps that session: the host's offer is
/// answered with it, its cleanup rule is untouched and nothing is written.
#[tokio::test]
async fn a_mob_created_for_a_session_keeps_that_session() {
    let storage = MobStorage::in_memory();
    let owner = SessionId::new();
    let mob = MobBuilder::new(definition_for_anchor_row("owned"), storage.clone())
        .with_session_service(session_service())
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await
        .expect("create a mob for an owner session");

    let answered = mob
        .ensure_owner_bridge_session(SessionId::new())
        .await
        .expect("the offer is answered");
    assert_eq!(answered, owner, "the session the mob was created for");
    assert_eq!(
        mob.owner_bridge_session_lifecycle_authority(),
        Some(OwnerBridgeSessionLifecycleAuthority {
            bridge_session_id: owner.clone(),
            destroy_on_owner_archive: true,
            implicit_delegation_mob: false,
        }),
        "the mob's own binding is as its create wrote it"
    );
    assert_eq!(
        owner_bindings(&storage).await,
        vec![owner],
        "the offer wrote no second binding"
    );
    mob.shutdown().await.expect("shutdown the mob");
}

/// A resume recovers the owner the host bound: the resumed mob holds it,
/// answers it to a new offer and writes no second binding.
#[tokio::test]
async fn a_resume_recovers_the_owner_the_host_bound() {
    let service = session_service();
    let directory = tempfile::tempdir().expect("anchor fixture");
    let storage =
        MobStorage::persistent(directory.path().join("mob.sqlite3")).expect("durable mob store");
    let created = MobBuilder::new(definition_for_anchor_row("resumed"), storage.clone())
        .with_session_service(service.clone())
        .create()
        .await
        .expect("the create succeeds");
    let offered = SessionId::new();
    created
        .ensure_owner_bridge_session(offered.clone())
        .await
        .expect("the mob takes the offered owner");
    created.shutdown().await.expect("shutdown the created mob");

    let resumed = MobBuilder::for_resume(storage.clone())
        .with_session_service(service)
        .resume()
        .await
        .expect("the mob resumes from its store");
    assert_eq!(
        resumed.owner_bridge_session_lifecycle_authority(),
        Some(anchor_of(&offered)),
        "the resumed mob has the owner its host bound"
    );
    let answered = resumed
        .ensure_owner_bridge_session(SessionId::new())
        .await
        .expect("an offer to the resumed mob is answered");
    assert_eq!(answered, offered, "the recovered owner stands");
    assert_eq!(
        owner_bindings(&storage).await,
        vec![offered],
        "the resume and the offer wrote no second binding"
    );
    resumed.shutdown().await.expect("shutdown the resumed mob");
}

/// MobMachine takes an owner binding in a running mob only. A stopped mob
/// answers the offer as an invalid transition and writes nothing; once it
/// runs again it takes the offer.
#[tokio::test]
async fn a_mob_that_is_not_running_takes_no_owner() {
    let storage = MobStorage::in_memory();
    let mob = MobBuilder::new(definition_for_anchor_row("stopped"), storage.clone())
        .with_session_service(session_service())
        .create()
        .await
        .expect("the create succeeds");
    mob.stop().await.expect("stop the mob");

    let refused = mob.ensure_owner_bridge_session(SessionId::new()).await;
    assert!(
        matches!(
            refused,
            Err(MobError::InvalidTransition {
                from: MobState::Stopped,
                to: MobState::Running,
            })
        ),
        "a stopped mob takes no owner: {refused:?}"
    );
    assert_eq!(mob.owner_bridge_session_lifecycle_authority(), None);
    assert_eq!(
        owner_bindings(&storage).await,
        Vec::<SessionId>::new(),
        "a refused offer writes nothing"
    );

    mob.resume().await.expect("the mob runs again");
    let offered = SessionId::new();
    let bound = mob
        .ensure_owner_bridge_session(offered.clone())
        .await
        .expect("a running mob takes the offer");
    assert_eq!(bound, offered);
    assert_eq!(owner_bindings(&storage).await, vec![offered]);
    mob.shutdown().await.expect("shutdown the mob");
}

/// A journal that cannot take the binding: the offer answers an error, and
/// MobMachine does not hold an owner the journal does not hold. The actor
/// stops for a cold start, as for every durable write whose outcome it
/// cannot know, so a later offer is not answered by this actor.
#[tokio::test]
async fn an_owner_binding_the_journal_refuses_is_not_held() {
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let storage = MobStorage::with_events_and_runtime_metadata(
        events.clone(),
        Arc::new(InMemoryMobRuntimeMetadataStore::new()),
    );
    let mob = MobBuilder::new(definition_for_anchor_row("refused"), storage.clone())
        .with_session_service(session_service())
        .create()
        .await
        .expect("the create succeeds");
    events.fail_appends_for("MobOwnerBridgeSessionBound").await;

    let refused = mob.ensure_owner_bridge_session(SessionId::new()).await;
    let error = match refused {
        Ok(owner) => panic!("the journal refuses the binding, yet the offer answered {owner}"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("fault-injected append failure for MobOwnerBridgeSessionBound"),
        "the offer fails at its journal write: {error}"
    );
    assert_eq!(
        mob.owner_bridge_session_lifecycle_authority(),
        None,
        "MobMachine holds no owner the journal does not hold"
    );
    assert_eq!(
        owner_bindings(&storage).await,
        Vec::<SessionId>::new(),
        "the refused binding is not in the journal"
    );
    let later = mob.ensure_owner_bridge_session(SessionId::new()).await;
    assert!(
        later.is_err(),
        "the actor stopped for a cold start and answers no later offer: {later:?}"
    );
}

/// The owner the host bound makes nobody an owner principal. The agent tool
/// surface takes a caller for the mob's owner only when the session that
/// surface is bound to is the mob's owner bridge session: a member's own
/// session is not, and neither is any other session. Only the offered
/// session itself would be, and no surface is bound to it.
#[tokio::test]
async fn the_owner_the_host_bound_makes_no_session_an_owner_principal() {
    let (mob, _service) = create_test_mob(sample_definition_with_turn_driven_worker()).await;
    let member_session = mob
        .spawn(
            ProfileName::from("worker"),
            AgentIdentity::from("w-1"),
            None,
        )
        .await
        .expect("seat a member")
        .bridge_session_id()
        .cloned()
        .expect("the member is session-backed");

    let offered = SessionId::new();
    mob.ensure_owner_bridge_session(offered.clone())
        .await
        .expect("the mob takes the offered owner");
    let state = mob
        .query_machine_state()
        .await
        .expect("query machine state");

    assert_ne!(
        member_session, offered,
        "the offered owner is no member's session"
    );
    assert_eq!(
        crate::MobControlPrincipal::from_owner_bridge_session(&member_session, &state),
        None,
        "a member's own session is no owner principal after the bind"
    );
    assert_eq!(
        crate::MobControlPrincipal::from_owner_bridge_session(&SessionId::new(), &state),
        None,
        "a session that is no surface's own is no owner principal after the bind"
    );
    assert_eq!(
        crate::MobControlPrincipal::from_owner_bridge_session(&offered, &state),
        Some(crate::MobControlPrincipal::Owner),
        "the principal is derived by identity with the owner bridge session alone"
    );
    mob.shutdown().await.expect("shutdown the mob");
}
