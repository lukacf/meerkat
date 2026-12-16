//! Destination selection through the public API and a real durable store.

use meerkat_connect::portable::{
    PortableTeam, PortableTeamError,
    selection::{ContentDigest, SelectionError, TeamSelector},
};
use toolkit_store::{SqliteStore, ToolkitStore, Transition};

const TEAM: &[u8] = include_bytes!("../fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";
const REALM: &str = "demo";

fn approved() -> ContentDigest {
    // Independent SHA-256 of the fixture as shipped, including whitespace.
    ContentDigest::parse("705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9")
        .unwrap()
}

fn update() -> (Vec<u8>, ContentDigest) {
    let updated = std::str::from_utf8(TEAM)
        .unwrap()
        .replace("weekly launch brief", "daily launch brief")
        .into_bytes();
    let digest = ContentDigest::of_bytes(&updated);
    assert_ne!(digest, approved());
    (updated, digest)
}

async fn ready(team: &PortableTeam) -> bool {
    team.definition.id.as_str() == PROJECT
        && team.roster.len() == 1
        && team.entrypoint.as_str() == "researcher:main"
        && team.edges.is_empty()
        && team.plan.requirements().unwrap().count() == 2
}

#[tokio::test]
async fn restart_and_rollback_require_fresh_readiness_and_fence_aba() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("teams.sqlite");
    let first = {
        let store = SqliteStore::open(&path).unwrap();
        let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
        let initial = selector
            .activate(None, &approved(), TEAM, ready)
            .await
            .unwrap();
        assert_eq!(initial.revision, 1);
        assert_eq!(initial.previous, None);
        assert!(!initial.generation.is_nil());
        assert!(matches!(
            selector.rollback(1, &approved(), TEAM, ready).await,
            Err(SelectionError::NotPrevious)
        ));
        initial
    };

    let store = SqliteStore::open_existing(&path).unwrap();
    let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
    let (recovered, team) = selector.recover(1, &approved(), TEAM, ready).await.unwrap();
    assert_eq!(recovered, first);
    assert_eq!(team.roster[0].identity, team.entrypoint);
    let (bytes, digest) = update();
    assert!(matches!(
        selector.recover(1, &digest, &bytes, ready).await,
        Err(SelectionError::NotCurrent)
    ));
    assert!(matches!(
        selector.recover(1, &approved(), &bytes, ready).await,
        Err(SelectionError::DigestMismatch)
    ));
    assert!(matches!(
        selector
            .recover(1, &approved(), TEAM, async |_| false)
            .await,
        Err(SelectionError::NotReady)
    ));

    let second = selector
        .activate(Some(1), &digest, &bytes, ready)
        .await
        .unwrap();
    assert_eq!(second.revision, 2);
    assert_eq!(second.active, digest);
    assert_eq!(second.previous, Some(approved()));
    assert_ne!(second.generation, first.generation);
    assert!(matches!(
        selector.rollback(2, &digest, &bytes, ready).await,
        Err(SelectionError::NotPrevious)
    ));
    assert!(matches!(
        selector.rollback(2, &approved(), &bytes, ready).await,
        Err(SelectionError::DigestMismatch)
    ));
    assert!(matches!(
        selector
            .rollback(2, &approved(), TEAM, async |_| false)
            .await,
        Err(SelectionError::NotReady)
    ));
    assert_eq!(selector.current().await.unwrap(), Some(second.clone()));

    let third = selector
        .rollback(2, &approved(), TEAM, ready)
        .await
        .unwrap();
    assert_eq!(third.revision, 3);
    assert_eq!(third.active, first.active);
    assert_eq!(third.previous, Some(digest.clone()));
    assert_ne!(third.generation, first.generation);
    assert_ne!(third.generation, second.generation);
    assert!(matches!(
        selector.activate(Some(1), &digest, &bytes, ready).await,
        Err(SelectionError::Conflict)
    ));
    assert_eq!(selector.current().await.unwrap(), Some(third));
}

#[tokio::test]
async fn only_reviewed_valid_bytes_reach_destination_checks() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("teams.sqlite")).unwrap();
    let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
    let changed = [TEAM, b" "].concat();
    assert!(matches!(
        selector
            .activate(None, &approved(), &changed, async |_| panic!())
            .await,
        Err(SelectionError::DigestMismatch)
    ));
    assert!(matches!(
        selector
            .activate(
                None,
                &ContentDigest::of_bytes(b"{}"),
                b"{}",
                async |_| panic!()
            )
            .await,
        Err(SelectionError::Team(PortableTeamError::Document))
    ));
    assert!(matches!(
        selector
            .activate(None, &approved(), TEAM, async |_| false)
            .await,
        Err(SelectionError::NotReady)
    ));
    assert_eq!(selector.current().await.unwrap(), None);
    let first = selector
        .activate(None, &approved(), TEAM, ready)
        .await
        .unwrap();
    assert!(matches!(
        selector.activate(Some(1), &approved(), TEAM, ready).await,
        Err(SelectionError::AlreadyActive)
    ));
    assert_eq!(selector.current().await.unwrap(), Some(first));
    let other = TeamSelector::new(&store, REALM, "other-project").unwrap();
    assert!(matches!(
        other
            .activate(None, &approved(), TEAM, async |_| panic!())
            .await,
        Err(SelectionError::Team(PortableTeamError::Project))
    ));
    for destination in [other, TeamSelector::new(&store, "other", PROJECT).unwrap()] {
        assert_eq!(destination.current().await.unwrap(), None);
    }
}

#[tokio::test]
async fn concurrent_creation_update_and_recovery_never_win_with_a_stale_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("teams.sqlite");
    let store = SqliteStore::open(&path).unwrap();
    let second = SqliteStore::open_existing(&path).unwrap();
    let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
    let other = TeamSelector::new(&second, REALM, PROJECT).unwrap();
    let result = selector
        .activate(None, &approved(), TEAM, async |_| {
            other
                .activate(None, &approved(), TEAM, ready)
                .await
                .unwrap();
            true
        })
        .await;
    assert!(matches!(result, Err(SelectionError::Conflict)));

    let (bytes, digest) = update();
    let result = selector
        .activate(Some(1), &digest, &bytes, async |_| {
            other
                .activate(Some(1), &digest, &bytes, ready)
                .await
                .unwrap();
            true
        })
        .await;
    assert!(matches!(result, Err(SelectionError::Conflict)));

    let result = selector
        .recover(2, &digest, &bytes, async |_| {
            other.rollback(2, &approved(), TEAM, ready).await.unwrap();
            true
        })
        .await;
    assert!(matches!(result, Err(SelectionError::Conflict)));
    assert_eq!(selector.current().await.unwrap().unwrap().revision, 3);
}

#[tokio::test]
async fn unavailable_storage_after_readiness_requires_reconciliation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("teams.sqlite");
    let store = SqliteStore::open(&path).unwrap();
    let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
    let first = selector
        .activate(None, &approved(), TEAM, ready)
        .await
        .unwrap();
    let (bytes, digest) = update();
    let result = selector
        .activate(Some(1), &digest, &bytes, async |_| {
            store.release_custody().await.unwrap();
            true
        })
        .await;
    assert!(matches!(result, Err(SelectionError::OutcomeUnknown)));
    assert!(matches!(
        selector.current().await,
        Err(SelectionError::Storage(_))
    ));
    let reopened = SqliteStore::open_existing(&path).unwrap();
    let selector = TeamSelector::new(&reopened, REALM, PROJECT).unwrap();
    assert_eq!(selector.current().await.unwrap(), Some(first));
}

#[tokio::test]
async fn replaying_a_well_formed_receipt_at_a_new_revision_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("teams.sqlite")).unwrap();
    let selector = TeamSelector::new(&store, REALM, PROJECT).unwrap();
    selector
        .activate(None, &approved(), TEAM, ready)
        .await
        .unwrap();
    let key = toolkit_store::StoreKey {
        realm: REALM.into(),
        owner: "portable-team-selection".into(),
        id: PROJECT.into(),
    };
    let record = store.get(&key).await.unwrap().unwrap();
    assert!(!record.data.body.to_string().contains("researcher"));
    store
        .compare_and_swap(Transition {
            key,
            expected_revision: 1,
            expected_digest: Some(record.content_digest),
            claim: None,
            data: record.data,
            events: vec![],
            effects: vec![],
        })
        .await
        .unwrap();
    assert!(matches!(
        selector.current().await,
        Err(SelectionError::InvalidRecord)
    ));
}
