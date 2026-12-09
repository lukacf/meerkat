//! The `memory` tool's `review_by`: what a member's call sets, moves and
//! clears, what the member is told, and what a session whose writes are
//! held for review cannot do.

use super::*;
use crate::memory::capabilities::{StewardStore as _, TaintableStore as _};
use crate::memory::taint::{ContentTrustConfig, SessionTaintTracker, TaintLlmWriteGate};

/// `2031-05-06` as a review-by time: the last millisecond of that day, UTC.
const END_OF_THE_DAY_MS: u64 = 1_935_878_399_999;
/// `2031-05-06T10:00:00+02:00`.
const TEN_IN_THE_MORNING_MS: u64 = 1_935_820_800_000;
/// `2032-01-01T00:00:00Z`.
const NEW_YEAR_MS: u64 = 1_956_528_000_000;

/// A member with the `memory` tool over a bundled store whose write gate
/// reads the member's session, as a host wires it.
struct Rig {
    store: SqliteAgentMemoryStore,
    dispatcher: Arc<dyn AgentToolDispatcher>,
    tracker: SessionTaintTracker,
    _dir: tempfile::TempDir,
}

async fn rig() -> Result<Rig, Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let tracker = SessionTaintTracker::new(ContentTrustConfig::default());
    store.set_llm_write_gate(Arc::new(TaintLlmWriteGate::new(
        Some(tracker.clone()),
        AgentMemoryLlmWrites::Observed,
    )));
    tracker.note_current_session(identity()?.as_str(), "session-1");
    let provider: Arc<dyn AgentMemoryProvider> = Arc::new(store.clone());
    let dispatcher = recorder_dispatcher(provider, AgentMemoryConfig::default())
        .await?
        .ok_or("the recorder registers over the bundled store")?;
    Ok(Rig {
        store,
        dispatcher,
        tracker,
        _dir: dir,
    })
}

impl Rig {
    /// The member's session reads untrusted content: from here the write
    /// gate holds what the member writes.
    fn read_untrusted_content(&self) -> Result<(), Box<dyn Error>> {
        self.tracker.observe_agent_event(
            identity()?.as_str(),
            &meerkat_core::event::AgentEvent::ToolResultReceived {
                id: "tool-1".to_string(),
                name: "web_search".to_string(),
                content: vec![meerkat_core::ContentBlock::Text {
                    text: "results".to_string(),
                }],
                is_error: false,
            },
        );
        Ok(())
    }

    /// The review-by times of the member's records, as `(record id, time)`.
    async fn times(&self) -> Result<Vec<(MemoryId, u64)>, Box<dyn Error>> {
        Ok(self
            .store
            .review_by_of(&own_scope()?)
            .await?
            .into_iter()
            .map(|time| (time.record_id, time.review_by_ms))
            .collect())
    }

    /// The member's active records as `(revision id, title)`, newest first.
    async fn records(&self) -> Result<Vec<(MemoryId, String)>, Box<dyn Error>> {
        Ok(self
            .store
            .manifest(&[own_scope()?], ManifestTier::Full)
            .await?
            .into_iter()
            .map(|meta| (meta.id, meta.title))
            .collect())
    }

    /// Whether the realm file holds the side table of the times.
    fn holds_the_side_table(&self) -> Result<bool, Box<dyn Error>> {
        let conn = rusqlite::Connection::open(self.store.path_for_realm("default"))?;
        let tables: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'memory_review_by'",
            [],
            |row| row.get(0),
        )?;
        Ok(tables == 1)
    }

    /// Leave the realm file as a later release leaves it: the side table
    /// with a column this build does not know, and its ledger row at that
    /// release's version.
    fn plant_a_later_storage(&self) -> Result<(), Box<dyn Error>> {
        let conn = rusqlite::Connection::open(self.store.path_for_realm("default"))?;
        conn.execute_batch(
            "ALTER TABLE memory_review_by ADD COLUMN reviewed_by TEXT; \
             UPDATE meerkat_schema SET version = 2 WHERE domain = 'meta-memory-review-by';",
        )?;
        Ok(())
    }

    /// The number of rows the side table holds, read as they are stored.
    fn stored_times(&self) -> Result<i64, Box<dyn Error>> {
        let conn = rusqlite::Connection::open(self.store.path_for_realm("default"))?;
        Ok(
            conn.query_row("SELECT count(*) FROM memory_review_by", [], |row| {
                row.get(0)
            })?,
        )
    }

    /// A record the member remembered without a time: its id.
    async fn remembered(&self, title: &str, body: &str) -> Result<MemoryId, Box<dyn Error>> {
        let (text, is_error) = call_memory_tool(
            &self.dispatcher,
            serde_json::json!({"action": "remember", "title": title, "body": body}),
        )
        .await?;
        assert!(!is_error, "{text}");
        self.records()
            .await?
            .into_iter()
            .find(|(_, found)| found == title)
            .map(|(id, _)| id)
            .ok_or_else(|| format!("the record '{title}' is stored: {text}").into())
    }
}

/// The scope the member's own records are kept in.
fn own_scope() -> Result<MemoryScope, Box<dyn Error>> {
    Ok(MemoryScope::Identity {
        realm: "default".to_string(),
        identity: identity()?.as_str().to_string(),
    })
}

/// The typed refusal of a call the tool refused with a tool error: its
/// `kind` and its message.
async fn refused(rig: &Rig, args: serde_json::Value) -> Result<(String, String), Box<dyn Error>> {
    let (message, data) = refusal(rig, args).await?;
    let kind = data
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("the refusal names no kind: {data}"))?;
    Ok((kind.to_string(), message))
}

/// The typed refusal of a call the tool refused with a tool error: its
/// message and its data.
async fn refusal(
    rig: &Rig,
    args: serde_json::Value,
) -> Result<(String, serde_json::Value), Box<dyn Error>> {
    let raw = serde_json::value::RawValue::from_string(args.to_string())?;
    let outcome = rig
        .dispatcher
        .dispatch(meerkat_core::types::ToolCallView {
            id: "call-1",
            name: MEMORY_TOOL_NAME,
            args: &raw,
        })
        .await;
    match outcome {
        Err(meerkat_core::ToolError::ExecutionFailedWithData { message, data }) => {
            Ok((message, data))
        }
        other => Err(format!("the call must be refused with a typed tool error: {other:?}").into()),
    }
}

/// The tool's schema names `review_by` as a string, and still takes no
/// property it does not name.
#[test]
fn the_tool_takes_a_review_by_string() {
    let schema = memory_tool_input_schema();
    assert_eq!(schema["properties"]["review_by"]["type"], "string");
    assert_eq!(schema["additionalProperties"], false);
}

/// A remember that names a date sets the record's time to the end of that
/// day in UTC, and one that names a date-time to that moment. The member is
/// told the time, and the store names the member as who set it.
#[tokio::test]
async fn a_remember_sets_the_time_it_names() -> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by": "2031-05-06",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("It is due for review by 2031-05-06T23:59:59.999Z."),
        "{text}"
    );
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour toll",
            "body": "The harbour toll is reviewed each spring.",
            "review_by": "2031-05-06T10:00:00+02:00",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("It is due for review by 2031-05-06T08:00:00.000Z."),
        "{text}"
    );

    let mut times: Vec<u64> = rig.times().await?.into_iter().map(|(_, at)| at).collect();
    times.sort_unstable();
    assert_eq!(times, vec![TEN_IN_THE_MORNING_MS, END_OF_THE_DAY_MS]);
    let set_by: Vec<_> = rig
        .store
        .review_by_of(&own_scope()?)
        .await?
        .into_iter()
        .map(|time| time.set_by)
        .collect();
    let member = crate::memory::records::MemoryAuthor::Agent {
        identity: identity()?.as_str().to_string(),
    };
    assert_eq!(set_by, vec![member.clone(), member]);
    Ok(())
}

/// A `review_by` the tool cannot read stores nothing: no record and no
/// time. Neither does one on an action that takes none, or a clear on a
/// record that does not exist yet.
#[tokio::test]
async fn a_review_by_the_tool_cannot_use_changes_nothing() -> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let kept = rig
        .remembered("Harbour pilot", "The harbour pilot boards at the buoy.")
        .await?;
    for args in [
        serde_json::json!({
            "action": "remember",
            "title": "Harbour dredging",
            "body": "The harbour is dredged again soon.",
            "review_by": "next spring",
        }),
        serde_json::json!({
            "action": "remember",
            "title": "Harbour dredging",
            "body": "The harbour is dredged again soon.",
            "review_by": "none",
        }),
        serde_json::json!({
            "action": "update",
            "memory_id": kept,
            "title": "Harbour pilots",
            "review_by": "2031-13-45",
        }),
        serde_json::json!({
            "action": "forget",
            "memory_id": kept,
            "review_by": "2031-05-06",
        }),
        serde_json::json!({
            "action": "recall",
            "review_by": "2031-05-06",
        }),
    ] {
        let (text, is_error) = call_memory_tool(&rig.dispatcher, args.clone()).await?;
        assert!(is_error, "{args}: {text}");
        assert!(text.contains("review_by"), "{args}: {text}");
    }
    assert_eq!(
        rig.records().await?,
        vec![(kept, "Harbour pilot".to_string())],
        "the one record, as it was"
    );
    assert_eq!(rig.times().await?, Vec::new());
    assert!(!rig.holds_the_side_table()?);
    Ok(())
}

/// An update that names a time and no field sets, moves and clears the
/// record's time and writes no revision. One that names nothing at all is
/// still refused.
#[tokio::test]
async fn an_update_that_names_only_a_time_changes_the_time_alone() -> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let id = rig
        .remembered("Harbour pilot", "The harbour pilot boards at the buoy.")
        .await?;

    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({"action": "update", "memory_id": id, "review_by": "2031-05-06"}),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(
        text.contains(&format!(
            "Memory {id} is due for review by 2031-05-06T23:59:59.999Z."
        )),
        "{text}"
    );
    assert_eq!(rig.times().await?, vec![(id.clone(), END_OF_THE_DAY_MS)]);

    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "update",
            "memory_id": id,
            "review_by": "2032-01-01T00:00:00Z",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(rig.times().await?, vec![(id.clone(), NEW_YEAR_MS)]);

    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({"action": "update", "memory_id": id, "review_by": "None"}),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(
        text.contains(&format!("Memory {id} has no review-by time now.")),
        "{text}"
    );
    assert_eq!(rig.times().await?, Vec::new());

    assert_eq!(
        rig.records().await?,
        vec![(id.clone(), "Harbour pilot".to_string())],
        "no revision was written: the record's active revision is the one it had"
    );
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({"action": "update", "memory_id": id}),
    )
    .await?;
    assert!(is_error, "{text}");
    assert!(text.contains("names at least one field"), "{text}");
    Ok(())
}

/// An update that names a field and a time does both, and the time is the
/// edited record's. A recall shows a record's time where it holds one and
/// shows the others as it always did.
#[tokio::test]
async fn an_update_sets_a_time_beside_its_fields_and_a_recall_shows_it()
-> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let dated = rig
        .remembered("Harbour pilot", "The harbour pilot boards at the buoy.")
        .await?;
    let undated = rig
        .remembered("Harbour light", "The harbour light is green.")
        .await?;

    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "update",
            "memory_id": dated,
            "title": "Harbour pilots",
            "review_by": "2031-05-06",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(text.contains(&format!("Updated memory {dated}")), "{text}");
    assert!(
        text.contains("It is due for review by 2031-05-06T23:59:59.999Z."),
        "{text}"
    );
    assert_eq!(rig.times().await?, vec![(dated.clone(), END_OF_THE_DAY_MS)]);

    let (text, is_error) =
        call_memory_tool(&rig.dispatcher, serde_json::json!({"action": "recall"})).await?;
    assert!(!is_error, "{text}");
    let recalled: Vec<serde_json::Value> = serde_json::from_str(&text)?;
    let shown = |id: &str| {
        recalled
            .iter()
            .find(|record| record["memory_id"] == id)
            .cloned()
            .ok_or_else(|| format!("the recall shows {id}: {text}"))
    };
    assert_eq!(
        shown(&dated)?["review_by"],
        "2031-05-06T23:59:59.999Z",
        "{text}"
    );
    assert!(
        shown(&undated)?.get("review_by").is_none(),
        "a record without a time is shown as it always was: {text}"
    );
    Ok(())
}

/// A session whose writes are held for review sets, moves and clears no
/// time. A record it writes is stored held, as before, and the answer says
/// that its time was not set. A call that names only a time is refused,
/// typed, in one form whatever it names: its own record, or an id no
/// record of its scope has.
#[tokio::test]
async fn a_session_whose_writes_are_held_changes_no_time() -> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let id = rig
        .remembered("Harbour pilot", "The harbour pilot boards at the buoy.")
        .await?;
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({"action": "update", "memory_id": id, "review_by": "2031-05-06"}),
    )
    .await?;
    assert!(!is_error, "{text}");
    rig.read_untrusted_content()?;

    // A remember: the record is stored held, and takes no time.
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour rumour",
            "body": "The harbour moves in June.",
            "review_by": "2032-01-01T00:00:00Z",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(text.contains("QUARANTINED"), "{text}");
    assert!(
        text.contains("Its review-by time was NOT changed"),
        "the answer says the time was not set: {text}"
    );

    // An update with a field: the edit is held, and the time stays.
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "update",
            "memory_id": id,
            "title": "Harbour pilots",
            "review_by": "none",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(text.contains("QUARANTINED"), "{text}");
    assert!(
        text.contains("Its review-by time was NOT changed"),
        "{text}"
    );

    // A call that names only a time: one typed refusal for every id.
    let mut refusals = Vec::new();
    for (memory_id, review_by) in [
        (id.as_str(), "2032-01-01T00:00:00Z"),
        (id.as_str(), "none"),
        ("mem-no-such-record", "2032-01-01T00:00:00Z"),
    ] {
        let (kind, message) = refused(
            &rig,
            serde_json::json!({
                "action": "update",
                "memory_id": memory_id,
                "review_by": review_by,
            }),
        )
        .await?;
        assert_eq!(kind, "review_by_held");
        assert!(message.contains("held for review"), "{message}");
        assert!(
            !message.contains(memory_id),
            "the refusal says nothing of the record: {message}"
        );
        refusals.push(message);
    }
    refusals.dedup();
    assert_eq!(
        refusals.len(),
        1,
        "one refusal for all of them: {refusals:?}"
    );

    assert_eq!(
        rig.times().await?,
        vec![(id, END_OF_THE_DAY_MS)],
        "the one time that was set before, as it was"
    );
    Ok(())
}

/// Where the realm's storage of the times is of a later version than this
/// build knows, as a step back from a later release leaves it, the member's
/// memory goes on working without times. A recall shows its records and no
/// time. A remember that names a time stores its record and says that the
/// time was not changed and why. A call that names only a time is refused,
/// typed, with both versions and nothing of the record, in one form
/// whatever it names. The time the later release kept is not touched.
#[tokio::test]
async fn a_later_storage_of_the_times_leaves_the_tool_working_without_them()
-> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let id = rig
        .remembered("Harbour pilot", "The harbour pilot boards at the buoy.")
        .await?;
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({"action": "update", "memory_id": id, "review_by": "2031-05-06"}),
    )
    .await?;
    assert!(!is_error, "{text}");
    rig.plant_a_later_storage()?;

    // A recall answers the record, without a time.
    let (text, is_error) =
        call_memory_tool(&rig.dispatcher, serde_json::json!({"action": "recall"})).await?;
    assert!(!is_error, "{text}");
    let recalled: Vec<serde_json::Value> = serde_json::from_str(&text)?;
    assert_eq!(recalled.len(), 1, "{text}");
    assert_eq!(recalled[0]["memory_id"], id.as_str(), "{text}");
    assert!(recalled[0].get("review_by").is_none(), "{text}");
    assert_eq!(rig.times().await?, Vec::new());

    // A remember that names a time: the record is stored, the time is not.
    let (text, is_error) = call_memory_tool(
        &rig.dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by": "2032-01-01T00:00:00Z",
        }),
    )
    .await?;
    assert!(!is_error, "the record is stored: {text}");
    assert!(text.starts_with("Stored memory "), "{text}");
    assert!(
        text.contains("Its review-by time was NOT changed")
            && text.contains("version 2")
            && text.contains("version 1"),
        "{text}"
    );
    assert_eq!(rig.records().await?.len(), 2);

    // A call that names only a time: one typed refusal for every id.
    let mut refusals = Vec::new();
    for (memory_id, review_by) in [
        (id.as_str(), "2032-01-01T00:00:00Z"),
        (id.as_str(), "none"),
        ("mem-no-such-record", "2032-01-01T00:00:00Z"),
    ] {
        let (message, data) = refusal(
            &rig,
            serde_json::json!({
                "action": "update",
                "memory_id": memory_id,
                "review_by": review_by,
            }),
        )
        .await?;
        assert_eq!(
            data,
            serde_json::json!({
                "kind": "review_by_storage_later",
                "retryable": false,
                "stored_version": 2,
                "known_version": 1,
            })
        );
        assert!(
            !message.contains(memory_id),
            "the refusal says nothing of the record: {message}"
        );
        refusals.push(message);
    }
    refusals.dedup();
    assert_eq!(
        refusals.len(),
        1,
        "one refusal for all of them: {refusals:?}"
    );

    assert_eq!(
        rig.stored_times()?,
        1,
        "the time the later release kept is as it was"
    );
    Ok(())
}

/// A provider that stores what a member writes and keeps no review-by
/// times.
struct WithoutTimes(SqliteAgentMemoryStore);

#[async_trait]
impl AgentMemoryProvider for WithoutTimes {
    async fn recall(
        &self,
        request: AgentMemoryRecallRequest,
    ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
        self.0.recall(request).await
    }

    async fn remember_authored(
        &self,
        scope: &MemoryScope,
        record: NewMemoryRecord,
        author: crate::memory::records::MemoryAuthor,
    ) -> Result<AuthoredWriteReceipt, AgentMemoryError> {
        self.0.remember_authored(scope, record, author).await
    }

    fn supports_authored_writes(&self) -> bool {
        true
    }
}

/// A time that could not be stored is never passed over in silence: the
/// record is stored, the call is no error, and the answer says that the
/// time was not stored and why.
#[tokio::test]
async fn a_time_that_was_not_stored_is_told_to_the_member() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let provider: Arc<dyn AgentMemoryProvider> = Arc::new(WithoutTimes(store.clone()));
    let dispatcher = recorder_dispatcher(provider, AgentMemoryConfig::default())
        .await?
        .ok_or("the recorder registers over a provider that stores a member's writes")?;

    let (text, is_error) = call_memory_tool(
        &dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by": "2031-05-06",
        }),
    )
    .await?;
    assert!(!is_error, "the record is stored: {text}");
    assert!(text.starts_with("Stored memory "), "{text}");
    assert!(
        text.contains(
            "Its review-by time was NOT stored: agent memory unsupported operation: provider \
             does not keep review-by times."
        ),
        "{text}"
    );
    let stored = store.manifest(&[own_scope()?], ManifestTier::Full).await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title, "Harbour rota");
    Ok(())
}

/// A person's own fact is a proposal to that person's operator memory, and
/// a proposal carries no time: a remember that names one files nothing.
#[tokio::test]
async fn a_persons_own_fact_takes_no_time() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let provider: Arc<dyn AgentMemoryProvider> = Arc::new(store.clone());
    let dispatcher = recorder_dispatcher(
        provider,
        AgentMemoryConfig {
            operator_scope: AgentMemoryOperatorScope::Provisional,
            ..AgentMemoryConfig::default()
        },
    )
    .await?
    .ok_or("the recorder registers")?;

    let (text, is_error) = call_memory_tool(
        &dispatcher,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour office hours",
            "body": "The harbour office opens at nine.",
            "epistemic": "operator_said",
            "review_by": "2031-05-06",
        }),
    )
    .await?;
    assert!(is_error, "{text}");
    assert!(text.contains("carries no review-by time"), "{text}");
    assert!(
        store
            .manifest(&[own_scope()?], ManifestTier::Full)
            .await?
            .is_empty()
    );
    Ok(())
}

/// The member's `memory` tool where its composition offers the two actions
/// over the usage audit's verdicts (`verdicts` and `keep`), as a host whose
/// memory steward is enabled wires it, over the rig's store.
async fn tool_with_the_verdict_actions(
    rig: &Rig,
) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn Error>> {
    let provider: Arc<dyn AgentMemoryProvider> = Arc::new(rig.store.clone());
    let customizer = AgentMemoryCustomizer::new(provider, AgentMemoryConfig::default())
        .with_verdict_review(true);
    let mut draft = draft();
    customizer
        .customize_build(&build_context()?, &durable_spec()?, &mut draft)
        .await?;
    draft
        .local_external_tools
        .dispatcher()
        .ok_or_else(|| "the recorder registers over the bundled store".into())
}

/// The ids of the member's records under an open verdict, as the tool's
/// `verdicts` lists them.
async fn under_an_open_verdict(
    tool: &Arc<dyn AgentToolDispatcher>,
) -> Result<Vec<String>, Box<dyn Error>> {
    let (text, is_error) =
        call_memory_tool(tool, serde_json::json!({"action": "verdicts"})).await?;
    assert!(!is_error, "{text}");
    if !text.starts_with('{') {
        assert_eq!(text, "No record of yours is under an open verdict.");
        return Ok(Vec::new());
    }
    let page: serde_json::Value = serde_json::from_str(&text)?;
    Ok(page["records"]
        .as_array()
        .ok_or("a page lists its records")?
        .iter()
        .filter_map(|record| record["memory_id"].as_str().map(str::to_string))
        .collect())
}

/// A tool that has the two actions over the usage audit's verdicts takes a
/// review-by time as every `memory` tool does: its schema names `review_by`
/// in the same words and adds what an update that names only a time does
/// not settle, a remember sets the time it names, a recall shows it, an
/// update may name the time alone, and "none" clears it.
#[tokio::test]
async fn a_tool_with_the_verdict_actions_takes_a_review_by_as_any_other()
-> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let tool = tool_with_the_verdict_actions(&rig).await?;
    let def = tool
        .tools()
        .iter()
        .find(|def| def.name.as_ref() == MEMORY_TOOL_NAME)
        .cloned()
        .ok_or("the member has a `memory` tool")?;
    assert_eq!(
        def.input_schema["properties"]["action"]["enum"],
        serde_json::json!([
            "remember",
            "update",
            "forget",
            "recall",
            "propose_to_mob",
            "verdicts",
            "keep"
        ]),
        "this is the tool with the two actions"
    );
    let every_tools = memory_tool_input_schema();
    let every_tools_words = every_tools["properties"]["review_by"]["description"]
        .as_str()
        .ok_or("every `memory` tool describes `review_by`")?;
    let review_by = &def.input_schema["properties"]["review_by"];
    assert_eq!(review_by["type"], "string");
    assert_eq!(
        review_by["description"],
        format!(
            "{every_tools_words} An update that names only `review_by` does not rewrite the \
             record, so it settles no verdict on it."
        ),
        "it describes `review_by` as every `memory` tool does, and says what a time alone \
         does not settle"
    );

    let (text, is_error) = call_memory_tool(
        &tool,
        serde_json::json!({
            "action": "remember",
            "title": "Harbour rota",
            "body": "The harbour rota changes in May.",
            "review_by": "2031-05-06",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("It is due for review by 2031-05-06T23:59:59.999Z."),
        "{text}"
    );
    let records = rig.records().await?;
    let [(id, _)] = records.as_slice() else {
        return Err(format!("one record is stored: {records:?}").into());
    };
    assert_eq!(rig.times().await?, vec![(id.clone(), END_OF_THE_DAY_MS)]);

    let (text, is_error) = call_memory_tool(&tool, serde_json::json!({"action": "recall"})).await?;
    assert!(!is_error, "{text}");
    let recalled: Vec<serde_json::Value> = serde_json::from_str(&text)?;
    assert_eq!(recalled.len(), 1, "{text}");
    assert_eq!(
        recalled[0]["review_by"], "2031-05-06T23:59:59.999Z",
        "{text}"
    );

    // An update that names the time alone moves it.
    let (text, is_error) = call_memory_tool(
        &tool,
        serde_json::json!({
            "action": "update",
            "memory_id": id,
            "review_by": "2032-01-01T00:00:00Z",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(rig.times().await?, vec![(id.clone(), NEW_YEAR_MS)]);

    // An update that names a field and "none" clears it.
    let (text, is_error) = call_memory_tool(
        &tool,
        serde_json::json!({
            "action": "update",
            "memory_id": id,
            "body": "The harbour rota changes in June.",
            "review_by": "none",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(rig.times().await?, Vec::new());
    Ok(())
}

/// The two actions over the usage audit's verdicts take no review-by time.
/// A `keep` and a `verdicts` that name one are refused before they do
/// anything, as a `forget`, a `recall` and a `propose_to_mob` are: the
/// verdict is not settled and no time is set. An update that names only a
/// time sets it and writes no new version of the record, so it settles no
/// verdict: the record stays under its open verdict until it is rewritten,
/// forgotten or kept.
#[tokio::test]
async fn a_review_by_on_a_verdict_action_is_refused_and_settles_nothing()
-> Result<(), Box<dyn Error>> {
    let rig = rig().await?;
    let tool = tool_with_the_verdict_actions(&rig).await?;
    let id = rig
        .remembered("Harbour rota", "The harbour rota changes in May.")
        .await?;
    rig.store
        .save_dream_audit_verdicts(
            "default",
            "run-1",
            vec![(
                id.clone(),
                "dead_weight".to_string(),
                "no reply leaned on this one".to_string(),
            )],
        )
        .await?;
    assert_eq!(under_an_open_verdict(&tool).await?, vec![id.clone()]);

    for (action, args) in [
        (
            "keep",
            serde_json::json!({
                "action": "keep",
                "memory_id": id,
                "reason": "the rota is still in force",
                "review_by": "2031-05-06",
            }),
        ),
        (
            "verdicts",
            serde_json::json!({"action": "verdicts", "review_by": "2031-05-06"}),
        ),
    ] {
        let (text, is_error) = call_memory_tool(&tool, args).await?;
        assert!(
            is_error,
            "a `{action}` that names a time is refused: {text}"
        );
        assert_eq!(
            text,
            format!(
                "`review_by` is set with action \"remember\" or \"update\"; action \"{action}\" \
                 takes none, and nothing was done"
            )
        );
        assert_eq!(
            under_an_open_verdict(&tool).await?,
            vec![id.clone()],
            "the verdict is not settled"
        );
        assert_eq!(rig.times().await?, Vec::new(), "no time is set");
    }

    // An update that names only a time sets it, writes no new version and
    // leaves the verdict open.
    let (text, is_error) = call_memory_tool(
        &tool,
        serde_json::json!({"action": "update", "memory_id": id, "review_by": "2031-05-06"}),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(rig.times().await?, vec![(id.clone(), END_OF_THE_DAY_MS)]);
    assert_eq!(
        rig.records().await?,
        vec![(id.clone(), "Harbour rota".to_string())],
        "no new version was written"
    );
    assert_eq!(
        under_an_open_verdict(&tool).await?,
        vec![id.clone()],
        "an update that names only a time settles no verdict"
    );

    // A keep that names no time settles the verdict, and the time stays.
    let (text, is_error) = call_memory_tool(
        &tool,
        serde_json::json!({
            "action": "keep",
            "memory_id": id,
            "reason": "the rota is still in force",
        }),
    )
    .await?;
    assert!(!is_error, "{text}");
    assert_eq!(under_an_open_verdict(&tool).await?, Vec::<String>::new());
    assert_eq!(rig.times().await?, vec![(id, END_OF_THE_DAY_MS)]);
    Ok(())
}
