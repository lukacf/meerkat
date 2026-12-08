//! What a create that is refused leaves in its storage.
//!
//! A create claims its supervisor's name before it writes anything, so a
//! create refused at that name writes nothing. A create that fails after it
//! wrote the mob's creation leaves the mob created
//! ([`MobBuilder::create`]), unless the caller asked for a create that
//! destroys what it created ([`MobBuilder::create_or_destroy`]).

use super::*;
use crate::store::private::MobEventStoreSealed as _;
use crate::store::{
    InMemoryMobEventStore, InMemoryMobIdentityStatusStore, InMemoryMobIdentityStore,
    InMemoryMobRunStore, InMemoryMobRuntimeMetadataStore, InMemoryMobSpecStore, MobEventStore,
    MobRuntimeMetadataStore, MobSpecStore,
};

fn definition_for_refusal_row(name: &str) -> MobDefinition {
    let mut definition = sample_definition();
    definition.id = MobId::from(format!("create-refusal-{name}-{}", Uuid::new_v4()));
    definition
}

/// Hold the supervisor name of `mob_id`, as a live mob under that id does,
/// until the answered bridge is shut down.
async fn hold_supervisor_name(
    mob_id: &MobId,
) -> crate::runtime::supervisor_bridge::MobSupervisorBridge {
    crate::runtime::supervisor_bridge::MobSupervisorBridge::new(
        mob_id,
        crate::store::SupervisorAuthorityRecord::generate(
            crate::runtime::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        ),
        None,
    )
    .await
    .expect("the incumbent holds the supervisor name")
}

fn refusing_hook() -> MobBeforeActivation {
    Arc::new(|_| Box::pin(async { Err(MobError::Internal("host binding refused".into())) }))
}

/// A create refused at its supervisor's name writes nothing: no event, no
/// creation record, no definition, no supervisor authority and no callback
/// claim verifier. The same create succeeds once the holder has ended.
#[tokio::test]
async fn a_create_refused_at_the_supervisor_name_writes_nothing() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let events = Arc::new(InMemoryMobEventStore::new());
    let specs = Arc::new(InMemoryMobSpecStore::new());
    let metadata = Arc::new(InMemoryMobRuntimeMetadataStore::new());
    let storage = MobStorage::custom_with_runtime_metadata(
        events.clone(),
        Arc::new(InMemoryMobRunStore::new()),
        specs.clone(),
        metadata.clone(),
        Arc::new(InMemoryMobIdentityStore::new()),
        Arc::new(InMemoryMobIdentityStatusStore::new()),
    );
    let definition = definition_for_refusal_row("name");
    let mob_id = definition.id.clone();
    let incumbent = hold_supervisor_name(&mob_id).await;
    let verifier = crate::MobClaimToken::mint()
        .expect("mint a claim token")
        .verifier();

    let refused = MobBuilder::new(definition.clone(), storage.clone())
        .with_session_service(service.clone())
        .with_callback_claim_verifier(verifier)
        .create()
        .await;
    assert!(
        matches!(&refused, Err(MobError::ParticipantNameOccupied { .. })),
        "the create is refused at the supervisor's name: {:?}",
        refused.as_ref().err()
    );

    assert!(
        events.replay_all().await.expect("event replay").is_empty(),
        "a create refused at the name must not append MobCreated"
    );
    assert_eq!(
        events
            .creation_record()
            .await
            .expect("creation record read"),
        None,
        "a create refused at the name must not write a creation record"
    );
    assert_eq!(
        specs.get_spec(&mob_id).await.expect("spec lookup"),
        None,
        "a create refused at the name must not persist the definition"
    );
    assert_eq!(
        metadata
            .load_supervisor_authority(&mob_id)
            .await
            .expect("authority lookup"),
        None,
        "a create refused at the name must not mint supervisor authority metadata"
    );
    assert_eq!(
        metadata
            .load_callback_claim_verifier(&mob_id)
            .await
            .expect("verifier lookup"),
        None,
        "a create refused at the name must leave no callback claim verifier"
    );

    incumbent.shutdown().await;
    let created = MobBuilder::new(definition, storage)
        .with_session_service(service)
        .create()
        .await
        .expect("the same create succeeds once the holder has ended");
    created.shutdown().await.expect("shutdown the created mob");
}

/// The same over a store file: the file holds no mob after the refusal, and
/// a create over it succeeds once the holder has ended.
#[tokio::test]
async fn a_create_refused_at_the_supervisor_name_leaves_its_store_file_without_a_mob() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let directory = tempfile::tempdir().expect("refusal fixture");
    let storage =
        MobStorage::persistent(directory.path().join("mob.sqlite3")).expect("durable mob store");
    let definition = definition_for_refusal_row("file");
    let mob_id = definition.id.clone();
    let incumbent = hold_supervisor_name(&mob_id).await;

    let refused = MobBuilder::new(definition.clone(), storage.clone())
        .with_session_service(service.clone())
        .create()
        .await;
    assert!(
        matches!(&refused, Err(MobError::ParticipantNameOccupied { .. })),
        "the create is refused at the supervisor's name: {:?}",
        refused.as_ref().err()
    );
    assert!(
        storage
            .is_event_log_empty()
            .await
            .expect("event log emptiness"),
        "the refused create left an event in the store"
    );
    assert_eq!(
        storage
            .unfinalized_creation_mob()
            .await
            .expect("creation record read"),
        None,
        "the refused create left a creation record in the store"
    );

    incumbent.shutdown().await;
    let created = MobBuilder::new(definition, storage)
        .with_session_service(service)
        .create()
        .await
        .expect("the same create succeeds over the same store once the holder has ended");
    created.shutdown().await.expect("shutdown the created mob");
}

/// A create that destroys what it created: a refusal after the mob's
/// creation was written leaves the storage holding no mob, and says so.
#[tokio::test]
async fn a_create_that_destroys_what_it_created_leaves_no_mob_after_a_late_refusal() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let directory = tempfile::tempdir().expect("refusal fixture");
    let storage =
        MobStorage::persistent(directory.path().join("mob.sqlite3")).expect("durable mob store");
    let definition = definition_for_refusal_row("late");
    let mob_id = definition.id.clone();

    let failure = MobBuilder::new(definition.clone(), storage.clone())
        .with_session_service(service.clone())
        .before_activation(refusing_hook())
        .create_or_destroy()
        .await
        .err()
        .expect("the host's activation hook refuses the create");
    assert!(
        matches!(&failure.error, MobError::Internal(message) if message == "host binding refused"),
        "the failure is the hook's refusal: {:?}",
        failure.error
    );
    assert!(
        failure.creation_kept.is_none(),
        "the creation was destroyed again: {:?}",
        failure.creation_kept
    );
    assert!(
        storage
            .is_event_log_empty()
            .await
            .expect("event log emptiness"),
        "the refused create left its events in the store"
    );
    assert_eq!(
        storage
            .unfinalized_creation_mob()
            .await
            .expect("creation record read"),
        None,
        "the refused create left a live creation record in the store"
    );
    assert_eq!(
        storage
            .runtime_metadata
            .load_supervisor_authority(&mob_id)
            .await
            .expect("authority lookup"),
        None,
        "the refused create left its supervisor authority in the store"
    );

    let created = MobBuilder::new(definition, storage)
        .with_session_service(service)
        .create()
        .await
        .expect("a create over the same store succeeds: the store holds no mob");
    created.shutdown().await.expect("shutdown the created mob");
}

/// The released contract of [`MobBuilder::create`] is unchanged: a create
/// refused after the mob's creation was written leaves the mob created, and
/// a retry is a resume (`before_activation_fresh_refusal_aborts_startup_and_allows_retry`).
#[tokio::test]
async fn a_plain_create_refused_late_still_leaves_the_mob_created() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let directory = tempfile::tempdir().expect("refusal fixture");
    let storage =
        MobStorage::persistent(directory.path().join("mob.sqlite3")).expect("durable mob store");
    let definition = definition_for_refusal_row("plain");
    let mob_id = definition.id.clone();

    let refused = MobBuilder::new(definition, storage.clone())
        .with_session_service(service.clone())
        .before_activation(refusing_hook())
        .create()
        .await;
    assert!(
        matches!(&refused, Err(MobError::Internal(message)) if message == "host binding refused"),
        "the failure is the hook's refusal: {:?}",
        refused.as_ref().err()
    );
    assert_eq!(
        storage
            .unfinalized_creation_mob()
            .await
            .expect("creation record read"),
        Some(mob_id),
        "a plain create keeps the mob it created"
    );
    let resumed = MobBuilder::for_resume(storage)
        .with_session_service(service)
        .resume()
        .await
        .expect("the retry of a plain create is a resume");
    resumed.shutdown().await.expect("shutdown the resumed mob");
}
