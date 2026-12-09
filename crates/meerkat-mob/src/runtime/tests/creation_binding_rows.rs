//! A create that binds its mob to an owner session writes that binding with
//! the mob's creation, in one step of the store: a store holds the creation
//! with its owner binding, or neither.
//!
//! The two were two writes. A create that was interrupted between them left
//! a mob in its store that had lost its owner.

use super::*;
use crate::store::private::MobEventStoreSealed as _;
use crate::store::{InMemoryMobRuntimeMetadataStore, MobEventStore};

fn definition_for_binding_row(name: &str) -> MobDefinition {
    let mut definition = sample_definition();
    definition.id = MobId::from(format!("creation-binding-{name}-{}", Uuid::new_v4()));
    definition
}

fn session_service() -> Arc<MockSessionService> {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    service
}

/// The binding a create with `owner` writes: a mob that ends with its
/// owner session's archive and is no delegation mob.
fn binding_of(owner: &SessionId) -> crate::runtime::OwnerBridgeSessionLifecycleAuthority {
    crate::runtime::OwnerBridgeSessionLifecycleAuthority {
        bridge_session_id: owner.clone(),
        destroy_on_owner_archive: true,
        implicit_delegation_mob: false,
    }
}

/// The cursor and the kind of each of a journal's events, the two kinds a
/// creation writes by name.
fn cursors_and_kinds(events: &[crate::event::MobEvent]) -> Vec<(u64, &'static str)> {
    events
        .iter()
        .map(|event| {
            let kind = match &event.kind {
                MobEventKind::MobCreated { .. } => "MobCreated",
                MobEventKind::MobOwnerBridgeSessionBound { .. } => "MobOwnerBridgeSessionBound",
                _ => "another event",
            };
            (event.cursor, kind)
        })
        .collect()
}

/// What a creation with an owner writes first: the mob's `MobCreated` at the
/// log's first cursor and its owner binding at the second.
const CREATION_WITH_OWNER: [(u64, &str); 2] =
    [(1, "MobCreated"), (2, "MobOwnerBridgeSessionBound")];

/// The first two events of the storage's journal.
async fn first_two_events(storage: &MobStorage) -> Vec<(u64, &'static str)> {
    let events = storage.events.replay_all().await.expect("event replay");
    cursors_and_kinds(&events).into_iter().take(2).collect()
}

/// A store that cannot take the owner binding does not take the creation
/// either: the create fails and leaves no creation behind, and the same
/// create succeeds over the same store once the store takes the binding.
/// The store is the fault store, which refuses an append by its kind.
#[tokio::test]
async fn a_create_whose_owner_binding_cannot_be_written_writes_no_creation() {
    let service = session_service();
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let storage = MobStorage::with_events_and_runtime_metadata(
        events.clone(),
        Arc::new(InMemoryMobRuntimeMetadataStore::new()),
    );
    let definition = definition_for_binding_row("refused");
    let owner = SessionId::new();
    events.fail_appends_for("MobOwnerBridgeSessionBound").await;

    let refused = MobBuilder::new(definition.clone(), storage.clone())
        .with_session_service(service.clone())
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await;
    let error = match refused {
        Ok(_) => panic!("the store refuses the owner binding"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("fault-injected append failure for MobOwnerBridgeSessionBound"),
        "the create fails at its owner binding: {error}"
    );
    assert_eq!(
        cursors_and_kinds(&events.replay_all().await.expect("event replay")),
        Vec::new(),
        "a create whose owner binding was not written left its creation in the log"
    );
    assert_eq!(
        events
            .creation_record()
            .await
            .expect("creation record read"),
        None,
        "a create whose owner binding was not written left its creation record"
    );

    events.allow_appends_for("MobOwnerBridgeSessionBound").await;
    let created = MobBuilder::new(definition, storage.clone())
        .with_session_service(service)
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await
        .expect("the same create succeeds once the store takes the binding");
    assert_eq!(first_two_events(&storage).await, CREATION_WITH_OWNER);
    assert_eq!(
        created.owner_bridge_session_lifecycle_authority(),
        Some(binding_of(&owner)),
        "the created mob has its owner"
    );
    created.shutdown().await.expect("shutdown the created mob");
}

/// The same on SQLite, where the store's own transaction holds the two
/// together. The store file refuses the log's second event (a trigger the
/// row puts on it), which is the owner binding: the creation is not
/// committed, and the file holds neither the creation's event nor its
/// record. Once the file takes the event, the same create succeeds over it.
#[tokio::test]
async fn a_sqlite_creation_whose_owner_binding_is_refused_commits_nothing() {
    let service = session_service();
    let directory = tempfile::tempdir().expect("binding fixture");
    let database = directory.path().join("mob.sqlite3");
    let storage = MobStorage::persistent(&database).expect("durable mob store");
    {
        let connection = rusqlite::Connection::open(&database).expect("open the store file");
        connection
            .execute_batch(
                "CREATE TRIGGER refuse_the_second_event
                 BEFORE INSERT ON mob_events
                 WHEN NEW.cursor = 2
                 BEGIN
                   SELECT RAISE(ABORT, 'forced failure of the second event');
                 END;",
            )
            .expect("the store file refuses its second event");
    }
    let definition = definition_for_binding_row("sqlite-refused");
    let owner = SessionId::new();

    let refused = MobBuilder::new(definition.clone(), storage.clone())
        .with_session_service(service.clone())
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await;
    assert!(
        refused.is_err(),
        "the store file refuses the owner binding, so the create fails"
    );
    assert!(
        storage
            .is_event_log_empty()
            .await
            .expect("event log emptiness"),
        "a creation whose owner binding was refused is committed in the store file"
    );
    assert_eq!(
        storage
            .unfinalized_creation_mob()
            .await
            .expect("creation record read"),
        None,
        "a creation whose owner binding was refused left its record in the store file"
    );

    {
        let connection = rusqlite::Connection::open(&database).expect("open the store file");
        connection
            .execute_batch("DROP TRIGGER refuse_the_second_event;")
            .expect("the store file takes its second event again");
    }
    let created = MobBuilder::new(definition, storage.clone())
        .with_session_service(service)
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await
        .expect("the same create succeeds over the same store file");
    assert_eq!(first_two_events(&storage).await, CREATION_WITH_OWNER);
    assert_eq!(
        storage
            .owner_bridge_binding()
            .await
            .expect("stored owner binding"),
        Some(binding_of(&owner)),
        "the store file holds the creation with its owner binding"
    );
    created.shutdown().await.expect("shutdown the created mob");
}

/// What a create with an owner leaves in its store is what it always left:
/// the mob's `MobCreated` at the log's first cursor and the owner binding at
/// the second, on SQLite and in memory. A reader of the store finds the same
/// two events at the same places as before.
#[tokio::test]
async fn a_create_with_an_owner_writes_the_creation_then_the_binding() {
    let directory = tempfile::tempdir().expect("binding fixture");
    let storages = [
        (
            "on SQLite",
            MobStorage::persistent(directory.path().join("mob.sqlite3"))
                .expect("durable mob store"),
        ),
        ("in memory", MobStorage::in_memory()),
    ];
    for (store, storage) in storages {
        let owner = SessionId::new();
        let created = MobBuilder::new(definition_for_binding_row("pinned"), storage.clone())
            .with_session_service(session_service())
            .with_owner_bridge_session_create_authority(owner.clone(), true, false)
            .create()
            .await
            .unwrap_or_else(|error| panic!("the create succeeds {store}: {error}"));
        assert_eq!(
            first_two_events(&storage).await,
            CREATION_WITH_OWNER,
            "the creation and its owner binding {store}"
        );
        assert_eq!(
            storage
                .owner_bridge_binding()
                .await
                .expect("stored owner binding"),
            Some(binding_of(&owner)),
            "the stored owner binding {store}"
        );
        created.shutdown().await.expect("shutdown the created mob");
    }
}

/// A create with no owner writes its `MobCreated` and no owner binding, as
/// before.
#[tokio::test]
async fn a_create_without_an_owner_writes_no_owner_binding() {
    let directory = tempfile::tempdir().expect("binding fixture");
    let storages = [
        (
            "on SQLite",
            MobStorage::persistent(directory.path().join("mob.sqlite3"))
                .expect("durable mob store"),
        ),
        ("in memory", MobStorage::in_memory()),
    ];
    for (store, storage) in storages {
        let created = MobBuilder::new(definition_for_binding_row("unowned"), storage.clone())
            .with_session_service(session_service())
            .create()
            .await
            .unwrap_or_else(|error| panic!("the create succeeds {store}: {error}"));
        let events = cursors_and_kinds(&storage.events.replay_all().await.expect("event replay"));
        assert_eq!(
            events.first(),
            Some(&(1, "MobCreated")),
            "the creation is the log's first event {store}"
        );
        assert!(
            events
                .iter()
                .all(|(_, kind)| *kind != "MobOwnerBridgeSessionBound"),
            "a mob no session owns has no owner binding {store}: {events:?}"
        );
        assert_eq!(
            storage
                .owner_bridge_binding()
                .await
                .expect("stored owner binding"),
            None,
            "no stored owner binding {store}"
        );
        created.shutdown().await.expect("shutdown the created mob");
    }
}

/// A resume recovers the owner binding the create wrote with the creation.
#[tokio::test]
async fn a_resume_recovers_the_owner_binding_written_with_the_creation() {
    let service = session_service();
    let directory = tempfile::tempdir().expect("binding fixture");
    let storage =
        MobStorage::persistent(directory.path().join("mob.sqlite3")).expect("durable mob store");
    let owner = SessionId::new();
    let created = MobBuilder::new(definition_for_binding_row("resumed"), storage.clone())
        .with_session_service(service.clone())
        .with_owner_bridge_session_create_authority(owner.clone(), true, false)
        .create()
        .await
        .expect("the create succeeds");
    created.shutdown().await.expect("shutdown the created mob");

    let resumed = MobBuilder::for_resume(storage)
        .with_session_service(service)
        .resume()
        .await
        .expect("the mob resumes from its store");
    assert_eq!(
        resumed.owner_bridge_session_lifecycle_authority(),
        Some(binding_of(&owner)),
        "the resumed mob has the owner its creation was written with"
    );
    resumed.shutdown().await.expect("shutdown the resumed mob");
}

/// The stores' own seam, on SQLite and in memory. A creation handed to a
/// store with its owner binding is appended whole: the creation at the
/// log's first cursor, the binding at the second, and a live subscriber
/// receives the two in that order. A second event that is not that mob's
/// owner binding refuses the creation before anything is written.
#[tokio::test]
async fn a_store_takes_a_creation_and_its_owner_binding_together_or_refuses_both() {
    let directory = tempfile::tempdir().expect("binding fixture");
    let storages = [
        (
            "on SQLite",
            MobStorage::persistent(directory.path().join("mob.sqlite3"))
                .expect("durable mob store"),
        ),
        ("in memory", MobStorage::in_memory()),
    ];
    for (store, storage) in storages {
        let definition = definition_for_binding_row("stored");
        let mob_id = definition.id.clone();
        let owner = SessionId::new();
        let created = NewMobEvent {
            mob_id: mob_id.clone(),
            timestamp: None,
            kind: MobEventKind::MobCreated {
                definition: Box::new(definition),
            },
        };
        let owner_binding_of = |mob_id: &MobId| NewMobEvent {
            mob_id: mob_id.clone(),
            timestamp: None,
            kind: MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id: owner.clone(),
                destroy_on_owner_archive: true,
                implicit_delegation_mob: false,
            },
        };

        let not_this_mobs_binding = [
            (
                "another mob's owner binding",
                owner_binding_of(&MobId::from("another-mob")),
            ),
            (
                "an event that is no owner binding",
                NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCompleted,
                },
            ),
        ];
        for (what, second) in not_this_mobs_binding {
            let refused = storage
                .events
                .append_creation(
                    created.clone(),
                    Some(second),
                    meerkat_core::service::MobIncarnationId::mint(),
                    &crate::MobProvenance::Host,
                )
                .await;
            assert!(
                matches!(&refused, Err(MobStoreError::Internal(_))),
                "a creation with {what} is refused {store}: {refused:?}"
            );
            assert!(
                storage
                    .is_event_log_empty()
                    .await
                    .expect("event log emptiness"),
                "a creation refused for {what} wrote an event {store}"
            );
            assert_eq!(
                storage
                    .unfinalized_creation_mob()
                    .await
                    .expect("creation record read"),
                None,
                "a creation refused for {what} wrote its record {store}"
            );
        }

        let mut live = storage.events.subscribe().expect("subscribe to the store");
        let stored = storage
            .events
            .append_creation(
                created,
                Some(owner_binding_of(&mob_id)),
                meerkat_core::service::MobIncarnationId::mint(),
                &crate::MobProvenance::Host,
            )
            .await
            .unwrap_or_else(|error| panic!("the creation is appended {store}: {error}"));
        assert_eq!(
            stored.cursor, 1,
            "the store answers the stored MobCreated {store}"
        );
        assert_eq!(
            first_two_events(&storage).await,
            CREATION_WITH_OWNER,
            "the creation and its owner binding {store}"
        );
        assert_eq!(
            storage
                .unfinalized_creation_mob()
                .await
                .expect("creation record read"),
            Some(mob_id),
            "the creation record {store}"
        );
        let mut received = Vec::new();
        for _ in 0..2 {
            let event = tokio::time::timeout(Duration::from_secs(10), live.recv())
                .await
                .unwrap_or_else(|_| panic!("a live event arrives {store}"))
                .unwrap_or_else(|error| panic!("a live event {store}: {error}"));
            received.push(event);
        }
        assert_eq!(
            cursors_and_kinds(&received),
            CREATION_WITH_OWNER,
            "a subscriber receives the creation, then its owner binding {store}"
        );
    }
}
