//! One ordered log of live read changes per destination generation. The
//! host owns the generation claim and validates sources. These records
//! select bindings only. They cannot issue, renew or revoke Core grants.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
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

// A retirement identifies the exact immutable add, including the source.
// Never write a new binding over an old one, even if all grants have ended.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Event {
    Add(Value),
    Retire { tool: String, digest: String },
}

impl Event {
    pub(super) fn retirement(row: &Value) -> Result<Self> {
        Ok(Self::Retire {
            tool: row["tool"].as_str().ok_or(INVALID)?.to_owned(),
            digest: RecordData {
                schema: "portable-team-live-read".into(),
                version: 1,
                body: row.clone(),
            }
            .digest()?,
        })
    }
}

fn validate(events: &[Event]) -> Result<()> {
    let mut scopes = BTreeSet::new();
    let mut tools = BTreeSet::new();
    let mut active = BTreeMap::new();
    for event in events {
        match event {
            Event::Add(row) => {
                let field = |name: &str| {
                    row[name]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(INVALID)
                };
                let scope = (field("member")?, field("operation")?, field("resource")?);
                field("purpose")?;
                let tool = field("tool")?;
                if row.as_object().is_none_or(|obj| obj.len() != 6)
                    || !row["source"].is_object()
                    || !scopes.insert(scope)
                    || !tools.insert(tool)
                {
                    return Err(INVALID.into());
                }
                active.insert(tool, (scope, row));
            }
            Event::Retire { tool, .. } => {
                let (scope, row) = active.remove(tool.as_str()).ok_or(INVALID)?;
                if event != &Event::retirement(row)? {
                    return Err(INVALID.into());
                }
                scopes.remove(&scope);
            }
        }
    }
    Ok(())
}

fn encode(generation: Uuid, events: &[Event], version: u32) -> Result<RecordData> {
    if generation.is_nil() || events.is_empty() {
        return Err(INVALID.into());
    }
    validate(events)?;
    let revision = events.len();
    let body = match version {
        // Preserve the exact original envelope for validation. Upgrade it
        // only on an explicit change, under the original revision and digest.
        1 => {
            let rows = events
                .iter()
                .map(|event| match event {
                    Event::Add(row) => Ok(row),
                    Event::Retire { .. } => Err(INVALID),
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            json!({"generation":generation,"revision":revision,"rows":rows})
        }
        2 => json!({"generation":generation,"revision":revision,"events":events}),
        _ => return Err(INVALID.into()),
    };
    Ok(RecordData {
        schema: SCHEMA.into(),
        version,
        body,
    })
}

fn decode(generation: Uuid, record: &StoredRecord) -> Result<Vec<Event>> {
    let events = match record.data.version {
        1 => record.data.body["rows"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .cloned()
            .map(Event::Add)
            .collect::<Vec<_>>(),
        2 => serde_json::from_value(record.data.body["events"].clone()).map_err(|_| INVALID)?,
        _ => return Err(INVALID.into()),
    };
    if record.key != key(generation)
        || record.revision != events.len() as u64
        || record.data.digest()? != record.content_digest
        || record.data != encode(generation, &events, record.data.version)?
    {
        return Err(INVALID.into());
    }
    Ok(events)
}

async fn current(store: &SqliteStore, generation: Uuid) -> Result<Option<StoredRecord>> {
    store.capabilities().require_durable_contract()?;
    if generation.is_nil() {
        return Err(INVALID.into());
    }
    Ok(store.get(&key(generation)).await?)
}

pub(super) async fn load(store: &SqliteStore, generation: Uuid) -> Result<Vec<Event>> {
    match current(store, generation).await? {
        Some(record) => decode(generation, &record),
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
    previous: &[Event],
    event: Event,
) -> Result<()> {
    let prior = current(store, generation).await?;
    let mut events = match &prior {
        Some(record) => decode(generation, record)?,
        None => Vec::new(),
    };
    if events != previous {
        return Err(CONFLICT.into());
    }
    events.push(event);
    let data = encode(generation, &events, 2)?;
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
    if decode(generation, &written).ok() != Some(events) {
        return Err(UNKNOWN.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(resource: &str, tool: &str) -> Event {
        Event::Add(json!({
            "member":"editor", "operation":"report.read", "resource":resource,
            "purpose":"daily", "tool":tool, "source":{"excerpt":resource}
        }))
    }

    fn fields(event: &mut Event) -> &mut Value {
        let Event::Add(row) = event else {
            panic!("expected an add")
        };
        row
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
        assert!(rows == [first, second]);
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
                fields(&mut changed[0])["source"]["excerpt"] = json!("edited");
                changed
            },
        ] {
            assert!(
                append(&reopened, generation, &wrong, third.clone())
                    .await
                    .is_err()
            );
        }
        assert!(load(&reopened, generation).await? == rows);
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
        fields(&mut changed)["purpose"] = json!("other");
        fields(&mut changed)["source"] = json!({"excerpt":"replacement"});
        let mut reused = binding("week", "read_one");
        fields(&mut reused)["member"] = json!("reviewer");
        let mut extra = binding("week", "read_two");
        fields(&mut extra)["unknown"] = json!(true);
        let mut malformed = binding("week", "read_two");
        fields(&mut malformed)["source"] = json!("wrong type");
        for invalid in [first, changed, reused, extra, malformed] {
            assert!(append(&store, generation, &prior, invalid).await.is_err());
        }
        assert!(load(&store, generation).await? == prior);
        Ok(())
    }

    #[tokio::test]
    async fn retire_exact_legacy_add_once_and_never_reuse_its_name() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
        let generation = Uuid::new_v4();
        let mut original = binding("today", "read_one");
        let row = fields(&mut original).clone();
        let key = key(generation);
        store
            .admit(AdmissionRequest {
                admission_key: key.id.clone(),
                key: key.clone(),
                data: RecordData {
                    schema: SCHEMA.into(),
                    version: 1,
                    body: json!({"generation":generation,"revision":1,"rows":[row]}),
                },
                events: vec![],
                effects: vec![],
            })
            .await?;
        let first = load(&store, generation).await?;
        assert!(first == [original.clone()]);
        assert_eq!(store.get(&key).await?.ok_or(INVALID)?.data.version, 1);

        let mut changed = row.clone();
        changed["source"]["excerpt"] = json!("not the approved call");
        let wrong = Event::retirement(&changed)?;
        assert!(append(&store, generation, &first, wrong).await.is_err());
        let retire = Event::retirement(&row)?;
        append(&store, generation, &first, retire.clone()).await?;
        let retired = load(&store, generation).await?;
        let record = store.get(&key).await?.ok_or(INVALID)?;
        assert_eq!(record.data.version, 2);
        assert_eq!(record.revision, 2);
        assert!(retired == [original.clone(), retire.clone()]);
        let mut tampered = record.clone();
        tampered.data.body["events"][0]["add"]["source"]["excerpt"] = json!("changed");
        tampered.content_digest = tampered.data.digest()?;
        assert!(decode(generation, &tampered).is_err());
        for invalid in [retire, original, binding("other", "read_one")] {
            assert!(append(&store, generation, &retired, invalid).await.is_err());
        }
        let fresh = binding("today", "read_two");
        assert!(
            append(&store, generation, &first, fresh.clone())
                .await
                .is_err()
        );
        append(&store, generation, &retired, fresh).await?;
        assert_eq!(load(&store, generation).await?.len(), 3);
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
            assert!(load(&right, generation).await? == prior);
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
        altered.data.body["events"][0]["add"]["source"] = json!({"excerpt":"changed"});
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
