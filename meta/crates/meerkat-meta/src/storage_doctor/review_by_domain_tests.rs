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
