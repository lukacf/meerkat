//! One ordered set of live read bindings per destination generation. The
//! host owns the generation claim and validates sources. These records
//! select bindings only. They cannot issue, renew or revoke Core grants.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use toolkit_store::{
    AdmissionOutcome, AdmissionRequest, RecordData, SqliteStore, StoreError, StoreKey,
    StoredRecord, ToolkitStore, Transition,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const SCHEMA: &str = "portable-team-live-reads";
const INVALID: &str = "Invalid stored live read bindings.";
const CONFLICT: &str = "Live read bindings changed. Review the running team again.";
const UNKNOWN: &str = "Live read write unconfirmed. Reload the bindings before retrying.";

fn key(generation: Uuid) -> StoreKey {
    StoreKey {
        realm: "local".into(),
        owner: SCHEMA.into(),
        id: generation.to_string(),
    }
}

fn encode(generation: Uuid, rows: &[Value]) -> Result<RecordData> {
    if generation.is_nil() || rows.is_empty() {
        return Err(INVALID.into());
    }
    let mut scopes = BTreeSet::new();
    let mut tools = BTreeSet::new();
    let mut digests = BTreeSet::new();
    for row in rows {
        let field = |name: &str| {
            row[name]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(INVALID)
        };
        let scope = (field("member")?, field("operation")?, field("resource")?);
        field("purpose")?;
        if row.as_object().is_none_or(|obj| obj.len() != 6)
            || !row["source"].is_object()
            || !scopes.insert(scope)
            || !tools.insert(field("tool")?)
        {
            return Err(INVALID.into());
        }
        // Use the store's canonical JSON digest regardless of map order.
        let data = RecordData {
            schema: "portable-team-live-read".into(),
            version: 1,
            body: row.clone(),
        };
        if !digests.insert(data.digest()?) {
            return Err(INVALID.into());
        }
    }
    // One append per store revision. The record checksum covers the
    // ordered bindings and the generation, including the entire source.
    Ok(RecordData {
        schema: SCHEMA.into(),
        version: 1,
        body: json!({"generation":generation,"revision":rows.len(),"rows":rows}),
    })
}

fn decode(generation: Uuid, record: &StoredRecord) -> Result<&[Value]> {
    let rows = record.data.body["rows"].as_array().ok_or(INVALID)?;
    if record.key != key(generation)
        || record.revision != rows.len() as u64
        || record.data.digest()? != record.content_digest
        || record.data != encode(generation, rows)?
    {
        return Err(INVALID.into());
    }
    Ok(rows)
}

async fn current(store: &SqliteStore, generation: Uuid) -> Result<Option<StoredRecord>> {
    store.capabilities().require_durable_contract()?;
    if generation.is_nil() {
        return Err(INVALID.into());
    }
    Ok(store.get(&key(generation)).await?)
}

pub(super) async fn load(store: &SqliteStore, generation: Uuid) -> Result<Vec<Value>> {
    match current(store, generation).await? {
        Some(record) => Ok(decode(generation, &record)?.to_vec()),
        None => Ok(Vec::new()),
    }
}

fn write_error(error: StoreError) -> &'static str {
    match error {
        StoreError::Conflict | StoreError::AdmissionConflict | StoreError::AlreadyExists => {
            CONFLICT
        }
        _ => UNKNOWN,
    }
}

pub(super) async fn append(
    store: &SqliteStore,
    generation: Uuid,
    previous: &[Value],
    row: Value,
) -> Result<()> {
    let prior = current(store, generation).await?;
    let existing = match &prior {
        Some(record) => decode(generation, record)?,
        None => &[],
    };
    if existing != previous {
        return Err(CONFLICT.into());
    }
    let mut rows = existing.to_vec();
    rows.push(row);
    let data = encode(generation, &rows)?;
    data.validate()?;
    let key = key(generation);
    let written = if let Some(record) = prior {
        store
            .compare_and_swap(Transition {
                key,
                expected_revision: record.revision,
                expected_digest: Some(record.content_digest),
                claim: None,
                data,
                events: vec![],
                effects: vec![],
            })
            .await
            .map_err(write_error)?
    } else {
        match store
            .admit(AdmissionRequest {
                admission_key: key.id.clone(),
                key,
                data,
                events: vec![],
                effects: vec![],
            })
            .await
            .map_err(write_error)?
        {
            AdmissionOutcome::Created(record) => record,
            AdmissionOutcome::Existing(_) => return Err(CONFLICT.into()),
        }
    };
    if decode(generation, &written).ok() != Some(rows.as_slice()) {
        return Err(UNKNOWN.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(resource: &str, tool: &str) -> Value {
        json!({
            "member":"editor", "operation":"report.read", "resource":resource,
            "purpose":"daily", "tool":tool, "source":{"excerpt":resource}
        })
    }

    #[tokio::test]
    async fn resume_keeps_the_exact_ordered_prefix_for_one_generation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("selection.sqlite");
        let generation = Uuid::new_v4();
        let store = SqliteStore::open(&path)?;
        assert!(load(&store, Uuid::nil()).await.is_err());
        assert!(load(&store, generation).await?.is_empty());
        let first = binding("today", "read_one");
        let second = binding("week", "read_two");
        append(&store, generation, &[], first.clone()).await?;
        let prior = load(&store, generation).await?;
        append(&store, generation, &prior, second.clone()).await?;
        store.release_custody().await?;
        let reopened = SqliteStore::open_existing(&path)?;
        let rows = load(&reopened, generation).await?;
        assert_eq!(rows, [first, second]);
        let other = Uuid::new_v4();
        assert!(load(&reopened, other).await?.is_empty());
        let third = binding("month", "read_three");
        for wrong in [
            prior,
            {
                let mut reversed = rows.clone();
                reversed.reverse();
                reversed
            },
            {
                let mut changed = rows.clone();
                changed[0]["source"]["excerpt"] = json!("edited");
                changed
            },
        ] {
            assert!(
                append(&reopened, generation, &wrong, third.clone())
                    .await
                    .is_err()
            );
        }
        assert_eq!(load(&reopened, generation).await?, rows);
        Ok(())
    }

    #[tokio::test]
    async fn a_scope_or_tool_cannot_be_rebound() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let first = binding("today", "read_one");
        append(&store, generation, &[], first.clone()).await?;
        let prior = load(&store, generation).await?;
        let mut changed = binding("today", "read_two");
        changed["purpose"] = json!("other");
        changed["source"] = json!({"excerpt":"replacement"});
        let mut reused = binding("week", "read_one");
        reused["member"] = json!("reviewer");
        let mut extra = binding("week", "read_two");
        extra["unknown"] = json!(true);
        let mut malformed = binding("week", "read_two");
        malformed["source"] = json!("wrong type");
        for invalid in [first, changed, reused, extra, malformed] {
            assert!(append(&store, generation, &prior, invalid).await.is_err());
        }
        assert_eq!(load(&store, generation).await?, prior);
        Ok(())
    }

    #[tokio::test]
    async fn two_writers_cannot_both_extend_the_same_review() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("selection.sqlite");
        let left = SqliteStore::open(&path)?;
        let right = SqliteStore::open_existing(&path)?;
        let generation = Uuid::new_v4();
        let mut prior = Vec::new();
        for (a, b) in [
            (binding("today", "read_one"), binding("week", "read_two")),
            (binding("month", "read_three"), binding("year", "read_four")),
        ] {
            let (first, second) = tokio::join!(
                append(&left, generation, &prior, a.clone()),
                append(&right, generation, &prior, b.clone()),
            );
            assert_ne!(first.is_ok(), second.is_ok());
            prior.push(if first.is_ok() { a } else { b });
            assert_eq!(load(&right, generation).await?, prior);
        }
        Ok(())
    }

    #[tokio::test]
    async fn corrupt_or_replayed_records_never_become_appendable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let first = binding("today", "read_one");
        append(&store, generation, &[], first.clone()).await?;
        let record = store.get(&key(generation)).await?.ok_or(INVALID)?;
        let mut altered = record.clone();
        altered.data.body["rows"][0]["source"] = json!({"excerpt":"changed"});
        assert!(decode(generation, &altered).is_err());
        let mut unexpected = record.clone();
        unexpected.data.body["unknown"] = json!(false);
        unexpected.content_digest = unexpected.data.digest()?;
        assert!(decode(generation, &unexpected).is_err());
        let other = Uuid::new_v4();
        let mut moved = record.clone();
        moved.key = key(other);
        assert!(decode(other, &moved).is_err());
        // A replay through the store has a valid checksum but a newer revision.
        store
            .compare_and_swap(Transition {
                key: record.key,
                expected_revision: record.revision,
                expected_digest: Some(record.content_digest),
                claim: None,
                data: record.data,
                events: vec![],
                effects: vec![],
            })
            .await?;
        assert!(load(&store, generation).await.is_err());
        assert!(
            append(&store, generation, &[first], binding("week", "read_two"))
                .await
                .is_err()
        );
        Ok(())
    }
}
