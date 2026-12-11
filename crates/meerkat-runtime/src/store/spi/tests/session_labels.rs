//! A session's labels through the host store adapters. The labels are part
//! of the session's document, so a save's catalog entry carries them and the
//! realm's session slot answers them in its listing, before and after the
//! realm is opened again.

use meerkat_core::session_store::SessionStore;

use super::*;
use crate::store::spi::SpiSessionStore;

fn labelled_session(labels: &BTreeMap<String, String>) -> meerkat_core::Session {
    let mut session = meerkat_core::Session::new();
    session.set_metadata("session_labels", serde_json::json!(labels));
    session
}

async fn save(store: &SpiRuntimeStore, session: &meerkat_core::Session) {
    store
        .commit_session_snapshot(
            &LogicalRuntimeId::for_session(session.id()),
            crate::store::SerializedSessionSnapshot {
                session_snapshot: serde_json::to_vec(session).unwrap().into(),
            },
        )
        .await
        .expect("the session's save commits");
}

/// The labels the catalog answers for `session`: its own entry's, and the
/// entry of the realm's listing.
async fn catalog_labels(
    store: &SpiRuntimeStore,
    session: &meerkat_core::Session,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let own = store
        .load_runtime_session_catalog_entry(&LogicalRuntimeId::for_session(session.id()))
        .await
        .expect("the entry reads")
        .expect("the session has an entry");
    let listed = RuntimeStore::list_runtime_session_catalog_entries(
        store,
        meerkat_core::SessionFilter::default(),
    )
    .await
    .expect("the catalog lists");
    let listed = listed
        .iter()
        .find(|entry| entry.session_id() == session.id())
        .expect("the listing holds the session");
    (own.labels().clone(), listed.labels().clone())
}

#[tokio::test]
async fn a_sessions_labels_are_in_its_catalog_entry_and_survive_a_reopen() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let labels = BTreeMap::from([
        ("env".to_string(), "test".to_string()),
        ("team".to_string(), "infra".to_string()),
    ]);
    let labelled = labelled_session(&labels);
    let unlabelled = meerkat_core::Session::new();
    save(&opened.1, &labelled).await;
    save(&opened.1, &unlabelled).await;

    assert_eq!(
        catalog_labels(&opened.1, &labelled).await,
        (labels.clone(), labels.clone()),
        "the entry of a save carries the document's labels"
    );
    assert_eq!(
        catalog_labels(&opened.1, &unlabelled).await,
        (BTreeMap::new(), BTreeMap::new()),
        "a document without labels has an entry without any"
    );

    let (_realm, store) = reopen(&host, opened).await;
    assert_eq!(
        catalog_labels(&store, &labelled).await,
        (labels.clone(), labels.clone()),
        "the entry carries the labels after the realm is opened again"
    );

    // The realm's session slot answers the labels as session metadata, in
    // one session's summary and in the listing.
    let slot = SpiSessionStore::new(Arc::new(store));
    let expected = serde_json::json!(labels);
    let meta = slot
        .load_meta(labelled.id())
        .await
        .expect("the slot reads the session's summary")
        .expect("the session is stored");
    assert_eq!(meta.metadata.get("session_labels"), Some(&expected));
    let listed = slot
        .list(meerkat_core::SessionFilter::default())
        .await
        .expect("the slot lists the sessions");
    assert_eq!(
        listed
            .iter()
            .find(|meta| &meta.id == labelled.id())
            .and_then(|meta| meta.metadata.get("session_labels")),
        Some(&expected),
        "the slot's listing answers the labels"
    );
    assert_eq!(
        listed
            .iter()
            .find(|meta| &meta.id == unlabelled.id())
            .map(|meta| meta.metadata.contains_key("session_labels")),
        Some(false),
        "and names none for a session without labels"
    );
}
