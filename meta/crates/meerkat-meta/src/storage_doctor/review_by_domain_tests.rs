//! The ledger domain of the review-by times in a realm's memory database,
//! as the doctor sees it: a realm file holds the domain or does not, and
//! both are in order.

use super::*;
use crate::identity_first::AgentMemoryProvider as _;
use crate::memory::records::{MemoryAuthor, MemoryKind, MemoryScope, NewMemoryRecord};
use crate::memory::sqlite_store::SqliteAgentMemoryStore;

/// The review-by times' domain is one a realm file holds or does not: the
/// memory store makes it at the first time that is set. The inventory
/// names it either way, without a version where the file does not hold it
/// and at its version where it does, and the two diagnoses hold the same
/// findings: none is about the domain.
#[tokio::test]
async fn a_realm_file_with_or_without_review_by_times_is_in_order()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let state = temp.path();
    let root = state.join("agent-memory");
    let store = SqliteAgentMemoryStore::open(&root)?;
    let desk = MemoryScope::Identity {
        realm: "alpha".to_string(),
        identity: "identity:desk".to_string(),
    };
    let written = store
        .remember_authored(
            &desk,
            NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: "Harbour office".to_string(),
                description: String::new(),
                body: "The harbour office opens at nine.".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Application,
        )
        .await?;
    let realm_file = root.join("alpha.sqlite3");
    let scope = DiagnoseScope::new(vec![state.to_path_buf()]);
    // The domain's entry in the inventory of the realm file: `None` where
    // the inventory does not name the domain, `Some(None)` where it names
    // it without a version.
    let review_by_version = |diagnosis: &StorageDiagnosis| {
        diagnosis
            .inventory
            .iter()
            .flat_map(|entry| entry.databases.iter())
            .find(|database| database.path == realm_file)
            .and_then(|database| {
                database
                    .domains
                    .iter()
                    .find(|(domain, _)| domain == MEMORY_REVIEW_BY_LEDGER_DOMAIN)
                    .map(|(_, version)| *version)
            })
    };
    let findings = |diagnosis: &StorageDiagnosis| {
        diagnosis
            .findings
            .iter()
            .map(|finding| (finding.code.clone(), finding.message.clone()))
            .collect::<Vec<_>>()
    };

    let without = diagnose_state_dir(&scope).await;
    assert!(!without.has_errors(), "{without:?}");
    assert_eq!(
        review_by_version(&without),
        Some(None),
        "named, without a version: {without:?}"
    );

    store
        .set_review_by(
            &desk,
            &written.memory_id,
            Some(1_000),
            MemoryAuthor::Application,
        )
        .await?;
    let with = diagnose_state_dir(&scope).await;
    assert!(!with.has_errors(), "{with:?}");
    assert_eq!(
        review_by_version(&with),
        Some(Some(1)),
        "named, at its version: {with:?}"
    );
    assert_eq!(
        findings(&with),
        findings(&without),
        "the domain adds no finding and takes none away"
    );
    assert!(
        findings(&with)
            .iter()
            .all(|(_, message)| !message.contains(MEMORY_REVIEW_BY_LEDGER_DOMAIN)),
        "no finding is about the domain"
    );
    Ok(())
}

/// A realm file whose storage of the times is of a later version than this
/// build knows, as a step back from a later release leaves it, gets one
/// finding: a warning on the file that names both versions. It is no error
/// of the diagnosis, and the inventory names the domain at the version the
/// file holds.
#[tokio::test]
async fn a_review_by_storage_of_a_later_version_is_one_warning()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let state = temp.path();
    let root = state.join("agent-memory");
    let desk = MemoryScope::Identity {
        realm: "alpha".to_string(),
        identity: "identity:desk".to_string(),
    };
    {
        let store = SqliteAgentMemoryStore::open(&root)?;
        let written = store
            .remember_authored(
                &desk,
                NewMemoryRecord {
                    kind: MemoryKind::Fact,
                    title: "Harbour office".to_string(),
                    description: String::new(),
                    body: "The harbour office opens at nine.".to_string(),
                    tags: Vec::new(),
                    evidence: Vec::new(),
                    verification: None,
                },
                MemoryAuthor::Application,
            )
            .await?;
        store
            .set_review_by(
                &desk,
                &written.memory_id,
                Some(1_000),
                MemoryAuthor::Application,
            )
            .await?;
    }
    let realm_file = root.join("alpha.sqlite3");
    // The later release's step: a column this build does not know, and the
    // ledger row at that release's version.
    let later_release = rusqlite::Connection::open(&realm_file)?;
    later_release.execute_batch(
        "ALTER TABLE memory_review_by ADD COLUMN reviewed_by TEXT; \
         UPDATE meerkat_schema SET version = 2 WHERE domain = 'meta-memory-review-by';",
    )?;
    drop(later_release);

    let diagnosis = diagnose_state_dir(&DiagnoseScope::new(vec![state.to_path_buf()])).await;
    assert!(!diagnosis.has_errors(), "{diagnosis:?}");
    let of_the_storage: Vec<&StorageFinding> = diagnosis
        .findings
        .iter()
        .filter(|finding| finding.code == FINDING_MEMORY_REVIEW_BY_LATER_VERSION)
        .collect();
    let [finding] = of_the_storage.as_slice() else {
        return Err(format!("one finding for the storage: {diagnosis:?}").into());
    };
    assert_eq!(finding.severity, FindingSeverity::Warning);
    assert_eq!(finding.path.as_deref(), Some(realm_file.as_path()));
    assert!(
        finding.message.contains("version 2") && finding.message.contains("version 1"),
        "the finding names both versions: {}",
        finding.message
    );
    let named_at = diagnosis
        .inventory
        .iter()
        .flat_map(|entry| entry.databases.iter())
        .find(|database| database.path == realm_file)
        .and_then(|database| {
            database
                .domains
                .iter()
                .find(|(domain, _)| domain == MEMORY_REVIEW_BY_LEDGER_DOMAIN)
                .map(|(_, version)| *version)
        });
    assert_eq!(
        named_at,
        Some(Some(2)),
        "the inventory names the domain at the file's version"
    );
    Ok(())
}
