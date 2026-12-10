use super::*;
use meerkat_core::event::AgentEvent;
use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::types::{RuntimeAppendOrigin, SessionId, SystemNoticeKind, SystemNoticeMessage};
use std::sync::atomic::AtomicUsize;

const RUNTIME: &str = "notice-runtime";
const IDENTITY: &str = "notice-worker";

fn notice(session: &SessionId, run: u128, input: u128) -> SystemNoticeMessage {
    let mut notice = SystemNoticeMessage::new(SystemNoticeKind::Generic, "Exact boundary notice.");
    notice.runtime_origin = Some(RuntimeAppendOrigin {
        session_id: session.clone(),
        run_id: RunId(uuid::Uuid::from_u128(run)),
        input_id: InputId(uuid::Uuid::from_u128(input)),
        append_ordinal: 0,
    });
    notice
}

fn frame(key: &str, session: &SessionId, kind: &str, payload: Value) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: key.to_string(),
        timestamp_ms: 1,
        runtime_key: RUNTIME.to_string(),
        identity: IDENTITY.to_string(),
        conversation_id: Some(IDENTITY.to_string()),
        session_id: Some(session.to_string()),
        kind: kind.to_string(),
        status: ConsoleFrameStatus::Completed,
        payload,
        source: ConsoleFrameSource {
            member_provenance: None,
            kind: ConsoleFrameSourceKind::ConsoleEvent,
            source_cursor: None,
        },
        source_event_id: None,
        interaction_id: None,
        turn_id: None,
        run_id: None,
        parent_frame_id: None,
        caused_by_frame_id: None,
    }
}

fn applied(key: &str, session: &SessionId, run: u128, input: u128) -> NewConsoleFrame {
    let mut frame = frame(
        key,
        session,
        "boundary_append_applied",
        json!(AgentEvent::BoundaryAppendApplied {
            run_id: RunId(uuid::Uuid::from_u128(run)),
            input_id: InputId(uuid::Uuid::from_u128(input)),
            content: "Model compatibility projection.".into(),
            append_count: 1,
            notices: vec![notice(session, run, input)],
            transcript_start: Some(2),
        }),
    );
    frame.run_id = Some(uuid::Uuid::from_u128(run).to_string());
    frame
}

fn attempt(run: u128, input: u128) -> (uuid::Uuid, uuid::Uuid) {
    (uuid::Uuid::from_u128(run), uuid::Uuid::from_u128(input))
}

async fn observe(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
) -> ConsoleLogResult<RuntimeNoticeObservation> {
    observe_runtime_notice_attempts(&aggregator.inner, RUNTIME, IDENTITY, &session.to_string())
        .await
}

#[tokio::test]
async fn notice_scan_reaches_exact_attempts_before_and_after_one_thousand_rows()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let mut expected = BTreeSet::new();
    let mut relevant_frontier = 0;
    for index in 0_u128..2_105 {
        let row = if [0, 999, 1_000, 2_000].contains(&index) {
            expected.insert(attempt(10, 100 + index));
            applied(&format!("applied-{index}"), &session, 10, 100 + index)
        } else {
            frame(
                &format!("noise-{index}"),
                &session,
                "text_delta",
                json!({ "delta": "." }),
            )
        };
        let is_notice = row.kind == "boundary_append_applied";
        let saved = aggregator.store().append_if_absent(row).await?.frame;
        if is_notice {
            relevant_frontier = saved.cursor.seq().ok_or("missing assigned cursor")?;
        }
    }
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(observed.observed_through, 2_105);
    assert_eq!(observed.relevant_frontier, relevant_frontier);
    assert_eq!(observed.attempts, expected);
    assert!(!observed.has_notice_history);
    assert!(observed.previous_snapshot.is_none());
    Ok(())
}

#[tokio::test]
async fn notice_scan_rejects_conflicting_source_scope_and_typed_attempt_identity()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let other_session = SessionId::new();
    let accepted = aggregator
        .store()
        .append_if_absent(applied("accepted", &session, 10, 20))
        .await?
        .frame;
    for index in 0..12 {
        let mut invalid = applied(&format!("invalid-{index}"), &session, 30, 40 + index);
        match index {
            0 => invalid.runtime_key = "other-runtime".to_string(),
            1 => invalid.session_id = Some(other_session.to_string()),
            2 => invalid.identity = "other-worker".to_string(),
            3 => invalid.source.kind = ConsoleFrameSourceKind::SessionHistory,
            4 => invalid.source.kind = ConsoleFrameSourceKind::Synthetic,
            5 => invalid.run_id = Some(uuid::Uuid::from_u128(31).to_string()),
            6 => invalid.payload["run_id"] = json!(uuid::Uuid::from_u128(31)),
            7 => invalid.payload["input_id"] = json!(uuid::Uuid::from_u128(99)),
            8 => {
                invalid.payload["notices"][0]["runtime_origin"]["session_id"] =
                    json!(other_session);
            }
            9 => {
                invalid.payload["notices"][0]["runtime_origin"]["run_id"] =
                    json!(uuid::Uuid::from_u128(31));
            }
            10 => {
                invalid.payload["notices"][0]["runtime_origin"]["input_id"] =
                    json!(uuid::Uuid::from_u128(99));
            }
            _ => invalid.payload["notices"][0]["runtime_origin"] = Value::Null,
        }
        aggregator.store().append_if_absent(invalid).await?;
    }
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(observed.attempts, BTreeSet::from([attempt(10, 20)]));
    assert_eq!(
        observed.relevant_frontier,
        accepted.cursor.seq().ok_or("missing assigned cursor")?
    );
    assert!(!observed.has_notice_history);
    assert!(observed.previous_snapshot.is_none());
    Ok(())
}

#[tokio::test]
async fn notice_scan_uses_latest_exact_history_snapshot_and_ignores_foreign_history()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let message = Message::SystemNotice(notice(&session, 10, 20));
    let mut history = frame(
        "history",
        &session,
        "system_notice",
        json!({ "message": message }),
    );
    history.source.kind = ConsoleFrameSourceKind::SessionHistory;
    let history = aggregator.store().append_if_absent(history).await?.frame;
    let first_observed = observe(&aggregator, &session).await?;
    let first = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &first_observed,
        &BTreeSet::new(),
        std::slice::from_ref(&message),
    )
    .ok_or("initial snapshot missing")?;
    let first = aggregator.store().append_if_absent(first).await?.frame;
    let observed = observe(&aggregator, &session).await?;
    let removed = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &[],
    )
    .ok_or("empty replacement snapshot missing")?;
    let removed = aggregator.store().append_if_absent(removed).await?.frame;
    for index in 0..3 {
        let mut foreign = frame(
            &format!("foreign-snapshot-{index}"),
            &session,
            "runtime_notice_snapshot",
            first.payload.clone(),
        );
        foreign.source.kind = ConsoleFrameSourceKind::SessionHistory;
        match index {
            0 => foreign.runtime_key = "other-runtime".to_string(),
            1 => foreign.session_id = Some(SessionId::new().to_string()),
            _ => foreign.source.kind = ConsoleFrameSourceKind::ConsoleEvent,
        }
        aggregator.store().append_if_absent(foreign).await?;
    }
    let mut foreign_history = frame(
        "foreign-history",
        &session,
        "system_notice",
        json!({ "message": message }),
    );
    foreign_history.runtime_key = "other-runtime".to_string();
    foreign_history.source.kind = ConsoleFrameSourceKind::SessionHistory;
    aggregator.store().append_if_absent(foreign_history).await?;
    let observed = observe(&aggregator, &session).await?;
    assert!(observed.has_notice_history);
    assert!(observed.attempts.is_empty());
    assert_eq!(
        observed.relevant_frontier,
        history.cursor.seq().ok_or("missing assigned cursor")?
    );
    assert_eq!(
        observed.previous_snapshot.as_ref().map(|row| &row.id),
        Some(&removed.id)
    );
    Ok(())
}

// The rows still live in the real in-memory store. This wrapper injects only a
// read boundary race, a page failure or a log that another connection commits
// to, not a simulated scan result.
struct ObservedStore {
    inner: InMemoryConsoleLogStore,
    append_after_cursor: std::sync::Mutex<Vec<NewConsoleFrame>>,
    query_count: AtomicUsize,
    fail_query: AtomicUsize,
    query_afters: std::sync::Mutex<Vec<Option<u64>>>,
    // How many more reads of the history prefix revision find a commit of
    // another connection since the read before, and how long each takes.
    outside_commits: std::sync::Mutex<(usize, Duration)>,
    outside_commits_seen: AtomicUsize,
    // When each pass read its session's history watermark: once a pass, at
    // its start.
    pass_starts: std::sync::Mutex<Vec<tokio::time::Instant>>,
}

impl ObservedStore {
    fn new(append_after_cursor: Vec<NewConsoleFrame>, fail_query: Option<usize>) -> Self {
        Self {
            inner: InMemoryConsoleLogStore::new(),
            append_after_cursor: std::sync::Mutex::new(append_after_cursor),
            query_count: AtomicUsize::new(0),
            fail_query: AtomicUsize::new(fail_query.unwrap_or(0)),
            query_afters: std::sync::Mutex::new(Vec::new()),
            outside_commits: std::sync::Mutex::new((0, Duration::ZERO)),
            outside_commits_seen: AtomicUsize::new(0),
            pass_starts: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Let each of the next `reads` reads of the history prefix revision
    /// find a commit of another connection since the read before it, and
    /// take `each_takes`. After them the log stands at the last commit.
    fn commit_from_outside_before_reads(&self, reads: usize, each_takes: Duration) {
        *self
            .outside_commits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = (reads, each_takes);
    }

    /// When each pass so far started, oldest first.
    fn pass_starts(&self) -> Vec<tokio::time::Instant> {
        self.pass_starts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl ConsoleLogStore for ObservedStore {
    async fn append_if_absent(&self, row: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.inner.append_if_absent(row).await
    }

    async fn update_frame_status(
        &self,
        id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.update_frame_status(id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        let call = self.query_count.fetch_add(1, Ordering::SeqCst) + 1;
        self.query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .push(query.after.as_ref().and_then(ConsoleCursor::seq));
        if self.fail_query.load(Ordering::SeqCst) == call {
            return Err(std::io::Error::other("injected later scan page failure").into());
        }
        self.inner.query_frames(query).await
    }

    async fn frame_by_dedupe_key(&self, key: &str) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.frame_by_dedupe_key(key).await
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        let observed = self.inner.latest_cursor().await?;
        let rows = std::mem::take(
            &mut *self
                .append_after_cursor
                .lock()
                .map_err(|_| std::io::Error::other("test row lock poisoned"))?,
        );
        for row in rows {
            self.inner.append_if_absent(row).await?;
        }
        Ok(observed)
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        self.inner.clear_frames().await
    }

    async fn history_prefix_revision(&self) -> ConsoleLogResult<Option<String>> {
        let commit_takes = {
            let mut left = self
                .outside_commits
                .lock()
                .map_err(|_| std::io::Error::other("outside commit lock poisoned"))?;
            if left.0 == 0 {
                None
            } else {
                left.0 -= 1;
                Some(left.1)
            }
        };
        if let Some(takes) = commit_takes {
            tokio::time::sleep(takes).await;
            self.outside_commits_seen.fetch_add(1, Ordering::SeqCst);
        }
        // A log no other connection committed to answers its own revision;
        // after such commits it stands at the last of them.
        match self.outside_commits_seen.load(Ordering::SeqCst) {
            0 => self.inner.history_prefix_revision().await,
            seen => Ok(Some(format!("outside-commit-{seen}"))),
        }
    }

    async fn record_source_watermark(
        &self,
        runtime: &str,
        kind: ConsoleFrameSourceKind,
        cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.inner
            .record_source_watermark(runtime, kind, cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime: &str,
        kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        if matches!(kind, ConsoleFrameSourceKind::SessionHistory) {
            self.pass_starts
                .lock()
                .map_err(|_| std::io::Error::other("pass start log lock poisoned"))?
                .push(tokio::time::Instant::now());
        }
        self.inner.source_watermark(runtime, kind).await
    }
}

#[tokio::test]
async fn notice_scan_observed_through_excludes_rows_appended_between_cursor_and_scan()
-> ConsoleLogResult<()> {
    let session = SessionId::new();
    let mut late_history = frame(
        "late-history",
        &session,
        "system_notice",
        json!({ "message": Message::SystemNotice(notice(&session, 11, 21)) }),
    );
    late_history.source.kind = ConsoleFrameSourceKind::SessionHistory;
    let mut late_snapshot = frame(
        "late-snapshot",
        &session,
        "runtime_notice_snapshot",
        json!({}),
    );
    late_snapshot.source.kind = ConsoleFrameSourceKind::SessionHistory;
    let store = Arc::new(ObservedStore::new(
        vec![
            applied("late-application", &session, 11, 21),
            late_history,
            late_snapshot,
        ],
        None,
    ));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    store
        .append_if_absent(applied("observed-application", &session, 10, 20))
        .await?;
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(observed.observed_through, 1);
    assert_eq!(observed.relevant_frontier, 1);
    assert_eq!(observed.attempts, BTreeSet::from([attempt(10, 20)]));
    assert!(!observed.has_notice_history);
    assert!(observed.previous_snapshot.is_none());
    assert_eq!(
        store
            .inner
            .latest_cursor()
            .await?
            .and_then(|cursor| cursor.seq()),
        Some(4)
    );
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &observed.attempt_strings(),
        &[],
    )
    .ok_or("settled snapshot missing")?;
    assert_eq!(snapshot.payload["observed_through"], "console:1");
    assert_eq!(
        snapshot.payload["settled_attempts"],
        json!([{
            "run_id": uuid::Uuid::from_u128(10), "input_id": uuid::Uuid::from_u128(20),
        }])
    );
    Ok(())
}

#[tokio::test]
async fn notice_scan_late_page_failure_returns_no_partial_observation() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), Some(2)));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    store
        .append_if_absent(applied("old-application", &session, 10, 20))
        .await?;
    for index in 0..1_005 {
        store
            .append_if_absent(frame(
                &format!("noise-{index}"),
                &session,
                "text_delta",
                json!({ "delta": "." }),
            ))
            .await?;
    }
    let result = observe(&aggregator, &session).await;
    assert!(
        result.is_err(),
        "a partial scan must not become a complete observation"
    );
    assert_eq!(store.query_count.load(Ordering::SeqCst), 2);
    let first_page = store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 1_000,
            ..Default::default()
        })
        .await?;
    let last_page = store
        .inner
        .query_frames(ConsoleTimelineQuery {
            after: first_page.frames.last().map(|row| row.cursor.clone()),
            limit: 1_000,
            ..Default::default()
        })
        .await?;
    let rows: Vec<_> = first_page
        .frames
        .into_iter()
        .chain(last_page.frames)
        .collect();
    assert_eq!(rows.len(), 1_006);
    assert!(rows.iter().all(|row| row.kind != "runtime_notice_snapshot"));
    assert!(rows.iter().any(|row| row.dedupe_key == "old-application"));
    Ok(())
}

#[tokio::test]
async fn notice_snapshot_rescan_publishes_changed_origin_offset_and_body_but_coalesces_identical_images()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let original = notice(&session, 10, 20);
    let mut changed_origin = original.clone();
    changed_origin
        .runtime_origin
        .as_mut()
        .ok_or("test origin missing")?
        .input_id = InputId(uuid::Uuid::from_u128(21));
    let mut changed_body = changed_origin.clone();
    changed_body.body = Some("Canonical text changed without changing identity.".to_string());
    let legacy = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        "Legacy context.",
    ));
    let images = [
        vec![Message::SystemNotice(original)],
        vec![Message::SystemNotice(changed_origin.clone())],
        vec![legacy.clone(), Message::SystemNotice(changed_origin)],
        vec![legacy, Message::SystemNotice(changed_body)],
    ];
    let mut previous_payload = None;
    for (index, messages) in images.iter().enumerate() {
        let observed = observe(&aggregator, &session).await?;
        let snapshot = runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observed,
            &BTreeSet::new(),
            messages,
        )
        .ok_or("changed image did not publish")?;
        assert_ne!(
            previous_payload.as_ref(),
            Some(&snapshot.payload["notices"])
        );
        assert_eq!(
            snapshot.payload["notices"][0]["offset"],
            usize::from(index >= 2)
        );
        previous_payload = Some(snapshot.payload["notices"].clone());
        let saved = aggregator.store().append_if_absent(snapshot).await?;
        assert_eq!(saved.disposition, AppendDisposition::Inserted);
        let rescanned = observe(&aggregator, &session).await?;
        assert_eq!(
            rescanned.previous_snapshot.as_ref().map(|row| &row.id),
            Some(&saved.frame.id)
        );
        assert!(
            runtime_notice_snapshot_frame(
                RUNTIME,
                IDENTITY,
                &session.to_string(),
                &rescanned,
                &BTreeSet::new(),
                messages
            )
            .is_none(),
            "unchanged image should coalesce"
        );
    }
    let rows = aggregator
        .store()
        .query_frames(ConsoleTimelineQuery {
            limit: 20,
            ..Default::default()
        })
        .await?;
    assert_eq!(rows.frames.len(), 4);
    Ok(())
}

async fn append_canonical_message(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
    offset: usize,
    message: &Message,
) -> ConsoleLogResult<Vec<ConsoleFrame>> {
    let mut saved = Vec::new();
    for row in frames_from_session_history_message_with_namespace(
        RUNTIME,
        IDENTITY,
        "",
        &session.to_string(),
        offset,
        serde_json::to_value(message)?,
    ) {
        saved.push(aggregator.store().append_if_absent(row).await?.frame);
    }
    Ok(saved)
}

fn assistant_message(text: &str) -> ConsoleLogResult<Message> {
    Ok(serde_json::from_value(json!({
        "role": "block_assistant",
        "blocks": [{ "block_type": "text", "data": { "text": text } }],
        "identity": {
            "interaction_id": uuid::Uuid::from_u128(50),
            "run_id": uuid::Uuid::from_u128(10),
        },
        "stop_reason": "end_turn",
        "created_at": "1970-01-01T00:00:00.100Z",
    }))?)
}

#[tokio::test]
async fn notice_snapshot_append_only_history_does_not_repeat_full_images() -> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let mut messages = vec![Message::SystemNotice(notice(&session, 10, 20))];
    let observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &messages,
    )
    .ok_or("initial snapshot missing")?;
    aggregator.store().append_if_absent(snapshot).await?;
    for index in 0..32 {
        let message = assistant_message(&format!("Completed answer {index}."))?;
        append_canonical_message(&aggregator, &session, messages.len(), &message).await?;
        messages.push(message);
        let observed = observe(&aggregator, &session).await?;
        assert!(
            runtime_notice_snapshot_frame(
                RUNTIME,
                IDENTITY,
                &session.to_string(),
                &observed,
                &BTreeSet::new(),
                &messages,
            )
            .is_none(),
            "append-only history must not republish old notices and positions"
        );
    }
    Ok(())
}

#[tokio::test]
async fn redacted_append_only_history_keeps_exact_dedupe_coordinates() -> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let mut messages = vec![Message::SystemNotice(notice(&session, 10, 20))];
    let first = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observe(&aggregator, &session).await?,
        &BTreeSet::new(),
        &messages,
    )
    .ok_or("initial snapshot")?;
    aggregator.store().append_if_absent(first).await?;
    for _ in 0..8 {
        let message = assistant_message("Repeated private answer.")?;
        for mut row in frames_from_session_history_message_with_namespace(
            RUNTIME,
            IDENTITY,
            "",
            &session.to_string(),
            messages.len(),
            serde_json::to_value(&message)?,
        ) {
            row.payload = json!({"text":"[host redacted]"});
            row.status = ConsoleFrameStatus::Redacted;
            aggregator.store().append_if_absent(row).await?;
        }
        messages.push(message);
        assert!(
            runtime_notice_snapshot_frame(
                RUNTIME,
                IDENTITY,
                &session.to_string(),
                &observe(&aggregator, &session).await?,
                &BTreeSet::new(),
                &messages
            )
            .is_none(),
            "redacted unchanged source rows need no removal snapshots"
        );
    }
    Ok(())
}

#[tokio::test]
async fn exact_survivor_cannot_lend_its_coordinate_to_earlier_repeated_row() -> ConsoleLogResult<()>
{
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let message = assistant_message("Repeated answer.")?;
    let older = append_canonical_message(&aggregator, &session, 0, &message)
        .await?
        .remove(0);
    let survivor = append_canonical_message(&aggregator, &session, 2, &message)
        .await?
        .remove(0);
    let filler = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        "Context.",
    ));
    let (positions, removed) = current_history_position_changes(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observe(&aggregator, &session).await?,
        &[filler.clone(), filler, message],
    );
    assert!(
        positions.is_empty(),
        "exact survivor stays at its original coordinate"
    );
    assert_eq!(removed, vec![older.id]);
    assert!(!removed.contains(&survivor.id));
    Ok(())
}

#[tokio::test]
async fn complete_notice_positions_remove_and_restore_original_coordinates() -> ConsoleLogResult<()>
{
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("Retained answer.")?;
    let original = append_canonical_message(&aggregator, &session, 1, &answer)
        .await?
        .into_iter()
        .next()
        .ok_or("answer frame")?;
    let observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        std::slice::from_ref(&durable),
    )
    .ok_or("removal snapshot")?;
    assert!(snapshot.payload.get("history_positions_mode").is_none());
    assert_eq!(snapshot.payload["history_positions"], json!([]));
    assert!(snapshot.payload.get("removed_history_frame_ids").is_none());
    aggregator.store().append_if_absent(snapshot).await?;
    let mut observed = observe(&aggregator, &session).await?;
    let messages = [durable, answer];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &messages,
        None,
    )
    .await?;
    let restored = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &messages,
    )
    .ok_or("restoration snapshot")?;
    assert_eq!(
        restored.payload["history_positions"],
        json!([{ "frame_id": original.id, "source_cursor": format!("{session}:1") }]),
        "a complete map explicitly restores the original coordinate"
    );
    assert!(restored.payload.get("removed_history_frame_ids").is_none());
    assert_eq!(
        aggregator
            .store()
            .frame_by_dedupe_key(&original.dedupe_key)
            .await?
            .ok_or("immutable frame")?,
        original
    );
    Ok(())
}

#[tokio::test]
async fn notice_scan_reuses_complete_frontier_and_only_reads_new_rows() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    for index in 0..2_005 {
        store
            .append_if_absent(frame(
                &format!("noise-{index}"),
                &session,
                "text_delta",
                json!({"delta":"."}),
            ))
            .await?;
    }
    let first = observe(&aggregator, &session).await?;
    let initial_queries = store.query_count.load(Ordering::SeqCst);
    assert_eq!(initial_queries, 3);
    assert_eq!(
        observe(&aggregator, &session).await?.observed_through,
        first.observed_through
    );
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        initial_queries,
        "unchanged frontier must not deserialize old identity frames again"
    );
    store
        .append_if_absent(applied("new-application", &session, 10, 20))
        .await?;
    assert_eq!(
        observe(&aggregator, &session).await?.attempts,
        BTreeSet::from([attempt(10, 20)])
    );
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        initial_queries + 1,
        "new frontier must scan only the appended suffix"
    );
    aggregator.clear_timeline_frames().await?;
    assert!(
        observe(&aggregator, &session).await?.attempts.is_empty(),
        "clearing the store must invalidate cached observations"
    );
    Ok(())
}

#[tokio::test]
async fn notice_snapshot_shrinking_history_moves_retained_tool_notice_and_answer_together()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let call: Message = serde_json::from_value(json!({
        "role": "block_assistant",
        "blocks": [{ "block_type": "tool_use", "data": {
            "id": "retained-tool", "name": "lookup_delivery", "args": { "request": "plan" },
        }}],
        "identity": {
            "interaction_id": uuid::Uuid::from_u128(50),
            "run_id": uuid::Uuid::from_u128(10),
        },
        "stop_reason": "tool_use",
        "created_at": "1970-01-01T00:00:00.100Z",
    }))?;
    let result: Message = serde_json::from_value(json!({
        "role": "tool_results",
        "results": [{ "tool_use_id": "retained-tool", "content": "Delivery is ready.", "is_error": false }],
        "created_at": "1970-01-01T00:00:00.200Z",
    }))?;
    let notice = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("The delivery plan is ready.")?;
    let tail = [call, result, notice, answer];
    let mut retained = Vec::new();
    for (index, message) in tail.iter().enumerate() {
        retained
            .extend(append_canonical_message(&aggregator, &session, index + 10, message).await?);
    }
    assert_eq!(
        retained.len(),
        4,
        "fixture must exercise actual call/result/notice/answer projections"
    );
    let original_frames = retained.clone();
    let mut current = vec![Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        "Compacted context.",
    ))];
    current.extend(tail);
    let observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &current,
    )
    .ok_or("shrinking image snapshot missing")?;
    let positions = snapshot.payload["history_positions"]
        .as_array()
        .ok_or("positions missing")?;
    assert_eq!(positions.len(), 3);
    let mut current_order = Vec::new();
    for (row, old_offset, new_offset) in [
        (&retained[0], 10, 1),
        (&retained[1], 11, 2),
        (&retained[3], 13, 4),
    ] {
        assert!(
            row.source
                .source_cursor
                .as_deref()
                .is_some_and(|cursor| cursor.starts_with(&format!("{session}:{old_offset}")))
        );
        let position = positions
            .iter()
            .find(|position| position["frame_id"] == row.id)
            .ok_or("retained row lost its exact position mapping")?;
        let cursor = position["source_cursor"]
            .as_str()
            .ok_or("mapped cursor missing")?;
        let expected_suffix = if row.kind == "tool_call_requested" {
            ":tool-call:0"
        } else if row.kind == "tool_execution_completed" {
            ":0"
        } else {
            ""
        };
        assert_eq!(cursor, format!("{session}:{new_offset}{expected_suffix}"));
        current_order.push((new_offset, row.kind.as_str()));
    }
    assert_eq!(snapshot.payload["notices"][0]["offset"], 3);
    assert_eq!(
        snapshot.payload["notices"][0]["message"],
        retained[2].payload["message"]
    );
    current_order.push((3, "system_notice"));
    current_order.sort_unstable();
    assert_eq!(
        current_order,
        vec![
            (1, "tool_call_requested"),
            (2, "tool_execution_completed"),
            (3, "system_notice"),
            (4, "text_complete")
        ]
    );
    let saved_snapshot = aggregator.store().append_if_absent(snapshot).await?.frame;
    let rows = aggregator
        .store()
        .query_frames(ConsoleTimelineQuery {
            limit: 20,
            ..Default::default()
        })
        .await?;
    assert_eq!(
        &rows.frames[..4],
        original_frames.as_slice(),
        "position observations do not rewrite canonical rows"
    );
    let rescanned = observe(&aggregator, &session).await?;
    assert_eq!(
        rescanned.previous_snapshot.as_ref().map(|row| &row.id),
        Some(&saved_snapshot.id)
    );
    assert!(
        runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &rescanned,
            &BTreeSet::new(),
            &current,
        )
        .is_none(),
        "an unchanged compacted image should coalesce after reconnect rescan"
    );
    Ok(())
}

#[tokio::test]
async fn notice_history_positions_pair_repeated_exact_occurrences_without_borrowing_lineage()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let message = assistant_message("Repeated authored answer.")?;
    let mut originals = Vec::new();
    // Arrival order deliberately disagrees with canonical order.
    for offset in [30, 10, 20] {
        originals.extend(append_canonical_message(&aggregator, &session, offset, &message).await?);
    }
    assert_eq!(originals.len(), 3);
    for index in 0..4 {
        let mut conflicting = frames_from_session_history_message_with_namespace(
            RUNTIME,
            IDENTITY,
            "",
            &session.to_string(),
            index,
            serde_json::to_value(&message)?,
        )
        .into_iter()
        .next()
        .ok_or("assistant fixture did not project")?;
        conflicting.dedupe_key = format!("conflict-{index}");
        match index {
            0 => conflicting.run_id = Some(uuid::Uuid::from_u128(11).to_string()),
            1 => conflicting.interaction_id = Some(uuid::Uuid::from_u128(51).to_string()),
            2 => conflicting.kind = "user_input".to_string(),
            _ => conflicting.payload["text"] = json!("Different canonical text."),
        }
        aggregator.store().append_if_absent(conflicting).await?;
    }
    let filler = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        "Context.",
    ));
    let current = [filler.clone(), message.clone(), filler, message];
    let observed = observe(&aggregator, &session).await?;
    let positions =
        current_history_positions(RUNTIME, IDENTITY, &session.to_string(), &observed, &current);
    assert_eq!(
        positions,
        vec![
            json!({ "frame_id": originals[1].id, "source_cursor": format!("{session}:1") }),
            json!({ "frame_id": originals[2].id, "source_cursor": format!("{session}:3") }),
        ],
        "only the two exact occurrences can claim current coordinates"
    );
    Ok(())
}

#[test]
fn notice_history_refresh_avoids_forcing_reads_for_stream_bursts_but_keeps_owner_boundaries() {
    let session = SessionId::new();
    let mut forced = 0;
    for index in 0..2_000 {
        let kind = match index % 4 {
            0 => "text_delta",
            1 => "reasoning_delta",
            2 => "tool_input_delta",
            _ => "tool_execution_started",
        };
        let mut streamed = frame(
            &format!("stream-{index}"),
            &session,
            kind,
            json!({ "delta": "streamed content", "source_sequence": index }),
        );
        streamed.source.source_cursor = Some(format!("runtime:{index}"));
        streamed.run_id = Some(uuid::Uuid::from_u128(10).to_string());
        forced += usize::from(console_event_should_refresh_session_history(&streamed));
    }
    assert_eq!(
        forced, 0,
        "the real source session must not force a full history read per delta"
    );
    for kind in [
        "interaction_complete",
        "interaction_failed",
        "message_delivery_failed",
        "run_completed",
        "run_failed",
        "run_cancelled",
        "boundary_append_applied",
        "boundary_appends_discarded",
        "transcript_rewrite_committed",
        "transcript_rewrite_audit_receipt_committed",
    ] {
        assert!(
            console_event_should_refresh_session_history(&frame(kind, &session, kind, json!({}))),
            "{kind} must retain its authoritative refresh trigger"
        );
    }
}

#[tokio::test]
async fn ordinary_notice_reanchors_before_durable_notice_and_answer_after_shrink()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let ordinary = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::Generic,
        "Keep the operator's constraints in view.",
    ));
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("Answer following both notices.")?;
    let mut retained = Vec::new();
    for (index, message) in [&ordinary, &durable, &answer].into_iter().enumerate() {
        retained
            .extend(append_canonical_message(&aggregator, &session, index + 10, message).await?);
    }
    assert_eq!(retained.len(), 3);
    let current = [
        Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::Generic,
            "Compacted context.",
        )),
        ordinary,
        durable,
        answer,
    ];
    let observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &current,
    )
    .ok_or("current notice image missing")?;
    assert_eq!(
        snapshot.payload["history_positions"],
        json!([
            { "frame_id": retained[0].id, "source_cursor": format!("{session}:1") },
            { "frame_id": retained[2].id, "source_cursor": format!("{session}:3") },
        ])
    );
    assert_eq!(
        snapshot.payload["notices"]
            .as_array()
            .ok_or("notice rows missing")?
            .len(),
        1
    );
    assert_eq!(snapshot.payload["notices"][0]["offset"], 2);
    assert_eq!(
        snapshot.payload["notices"][0]["message"],
        retained[1].payload["message"]
    );
    assert!(
        retained[0].payload["message"]
            .get("runtime_origin")
            .is_none(),
        "the legacy notice is reanchored without manufacturing a runtime origin"
    );
    Ok(())
}

#[tokio::test]
async fn history_position_occurrences_order_tool_result_subindices_numerically()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let repeated = json!({ "tool_use_id": "reused-result", "content": "Same exact result.", "is_error": false });
    let old_results: Vec<_> = (0..11).map(|index| {
        if [2, 10].contains(&index) { repeated.clone() }
        else { json!({ "tool_use_id": format!("other-{index}"), "content": "Other result.", "is_error": false }) }
    }).collect();
    let old: Message = serde_json::from_value(json!({
        "role": "tool_results", "results": old_results, "created_at": "1970-01-01T00:00:00.100Z",
    }))?;
    let projected = frames_from_session_history_message_with_namespace(
        RUNTIME,
        IDENTITY,
        "",
        &session.to_string(),
        10,
        serde_json::to_value(old)?,
    );
    assert_eq!(projected.len(), 11);
    let mut selected = Vec::new();
    // A string sort and arrival-order sort would both choose index 10 first.
    for index in [10, 2] {
        selected.push(
            aggregator
                .store()
                .append_if_absent(projected[index].clone())
                .await?
                .frame,
        );
    }
    let current_results: Message = serde_json::from_value(json!({
        "role": "tool_results", "results": [repeated.clone(), repeated],
        "created_at": "1970-01-01T00:00:00.100Z",
    }))?;
    let current = [
        Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::Generic,
            "Context.",
        )),
        current_results,
    ];
    let observed = observe(&aggregator, &session).await?;
    let positions =
        current_history_positions(RUNTIME, IDENTITY, &session.to_string(), &observed, &current);
    assert_eq!(
        positions,
        vec![
            json!({ "frame_id": selected[1].id, "source_cursor": format!("{session}:1:0") }),
            json!({ "frame_id": selected[0].id, "source_cursor": format!("{session}:1:1") }),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn oversized_history_bodies_keep_the_cached_notice_frontier() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    // Exceed the old payload cache cap with real serialized history bodies.
    for offset in 0..10 {
        append_canonical_message(
            &aggregator,
            &session,
            offset,
            &assistant_message(&"large exact answer ".repeat(64 * 1024))?,
        )
        .await?;
    }
    let initial = observe(&aggregator, &session).await?;
    let queries = store.query_count.load(Ordering::SeqCst);
    assert_eq!(initial.canonical_frames.len(), 10);
    assert!(initial.retained_bytes < EARLIER_CUT);
    assert_eq!(
        observe(&aggregator, &session).await?.observed_through,
        initial.observed_through
    );
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        queries,
        "large bodies must not permanently evict an unchanged scan frontier"
    );
    store
        .append_if_absent(applied("suffix-notice", &session, 10, 20))
        .await?;
    assert_eq!(
        observe(&aggregator, &session).await?.attempts,
        BTreeSet::from([attempt(10, 20)])
    );
    assert_eq!(store.query_count.load(Ordering::SeqCst), queries + 1);
    Ok(())
}

#[tokio::test]
async fn successive_compactions_publish_survivors_without_cumulative_removals()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let a = assistant_message("First canonical answer.")?;
    let b = assistant_message("Second canonical answer.")?;
    let first = append_canonical_message(&aggregator, &session, 1, &a)
        .await?
        .remove(0);
    let second = append_canonical_message(&aggregator, &session, 2, &b)
        .await?
        .remove(0);
    let mut observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &[durable.clone(), b.clone()],
    )
    .ok_or("first compaction")?;
    assert!(snapshot.payload.get("history_positions_mode").is_none());
    assert!(snapshot.payload.get("removed_history_frame_ids").is_none());
    assert_eq!(
        snapshot.payload["history_positions"],
        json!([
            { "frame_id": second.id, "source_cursor": format!("{session}:1") }
        ])
    );
    aggregator.store().append_if_absent(snapshot).await?;
    observed = observe(&aggregator, &session).await?;
    assert_eq!(
        observed.canonical_frames.len(),
        1,
        "removed descriptors must leave the cache"
    );
    let final_image = [durable.clone()];
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &final_image,
    )
    .ok_or("second compaction")?;
    assert_eq!(snapshot.payload["history_positions"], json!([]));
    assert!(snapshot.payload.get("removed_history_frame_ids").is_none());
    assert!(!serde_json::to_string(&snapshot.payload)?.contains(&first.id));
    aggregator.store().append_if_absent(snapshot).await?;
    observed = observe(&aggregator, &session).await?;
    assert!(observed.canonical_frames.is_empty());
    assert!(
        runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observed,
            &BTreeSet::new(),
            &final_image
        )
        .is_none()
    );
    // Restoring an original source coordinate must recover its durable id even
    // after its compact cache descriptor was removed.
    let restored = [durable, a, b];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &restored,
        None,
    )
    .await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &restored,
    )
    .ok_or("restored image")?;
    assert_eq!(
        snapshot.payload["history_positions"],
        json!([
            { "frame_id": first.id, "source_cursor": format!("{session}:1") },
            { "frame_id": second.id, "source_cursor": format!("{session}:2") }
        ])
    );
    Ok(())
}

struct RedactNoticeAndHistory;
impl ConsoleVisibilityPolicy for RedactNoticeAndHistory {
    fn redact_payload(&self, row: &NewConsoleFrame) -> Option<Value> {
        (row.source.kind == ConsoleFrameSourceKind::SessionHistory).then(|| {
            let mut payload = row.payload.clone();
            if row.kind == "runtime_notice_snapshot" {
                if let Some(notices) = payload["notices"].as_array_mut() {
                    for notice in notices {
                        notice["message"]["body"] = json!("[host redacted]");
                    }
                }
            } else {
                payload = json!({ "text": "[host redacted]" });
            }
            payload
        })
    }
}

#[tokio::test]
async fn stored_redacted_snapshots_coalesce_after_reopen_and_append_after_compaction()
-> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("redacted-notices.sqlite");
    let session = SessionId::new();
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("Private retained answer.")?;
    let policy: Arc<dyn ConsoleVisibilityPolicy> = Arc::new(RedactNoticeAndHistory);
    {
        let aggregator = MetaConsoleAggregator::new(Arc::new(SqliteConsoleLogStore::open(&path)?));
        for row in frames_from_session_history_message_with_namespace(
            RUNTIME,
            IDENTITY,
            "",
            &session.to_string(),
            10,
            serde_json::to_value(&answer)?,
        ) {
            append_and_emit_with_policy(&aggregator.inner, row, policy.clone()).await?;
        }
        let observed = observe(&aggregator, &session).await?;
        let snapshot = runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observed,
            &BTreeSet::new(),
            &[durable.clone(), answer.clone()],
        )
        .ok_or("compacted snapshot")?;
        assert_eq!(
            snapshot.payload["history_positions"]
                .as_array()
                .ok_or("positions")?
                .len(),
            1,
            "pre-policy canonical witness must match a moved redacted row"
        );
        let stored = append_and_emit_with_policy(&aggregator.inner, snapshot, policy.clone())
            .await?
            .frame;
        assert_eq!(
            stored.payload["notices"][0]["message"]["body"],
            "[host redacted]"
        );
        assert!(!serde_json::to_string(&stored)?.contains("Exact boundary notice."));
        assert!(!serde_json::to_string(&stored)?.contains("Private retained answer."));
    }
    let aggregator = MetaConsoleAggregator::new(Arc::new(SqliteConsoleLogStore::open(&path)?));
    let mut messages = vec![durable, answer];
    for index in 0..16 {
        let observed = observe(&aggregator, &session).await?;
        assert!(
            runtime_notice_snapshot_frame(
                RUNTIME,
                IDENTITY,
                &session.to_string(),
                &observed,
                &BTreeSet::new(),
                &messages
            )
            .is_none(),
            "stored redaction and appended history must not republish a full image"
        );
        let added = assistant_message(&format!("Appended private answer {index}."))?;
        for row in frames_from_session_history_message_with_namespace(
            RUNTIME,
            IDENTITY,
            "",
            &session.to_string(),
            messages.len(),
            serde_json::to_value(&added)?,
        ) {
            append_and_emit_with_policy(&aggregator.inner, row, policy.clone()).await?;
        }
        messages.push(added);
        aggregator
            .store()
            .append_if_absent(frame(
                &format!("terminal-{index}"),
                &session,
                "run_completed",
                json!({"run_id":uuid::Uuid::from_u128(10)}),
            ))
            .await?;
    }
    let rows = aggregator
        .store()
        .query_frames(ConsoleTimelineQuery {
            limit: 100,
            ..Default::default()
        })
        .await?;
    assert_eq!(
        rows.frames
            .iter()
            .filter(|row| row.kind == "runtime_notice_snapshot")
            .count(),
        1
    );
    assert!(!serde_json::to_string(&rows.frames)?.contains("Private retained answer."));
    Ok(())
}

#[tokio::test]
async fn compacted_payload_history_reclaims_cache_bytes_and_keeps_suffix_scan()
-> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let mut messages = vec![Message::SystemNotice(notice(&session, 10, 20))];
    for index in 0..12 {
        let message =
            assistant_message(&format!("{index}:{}", "private content ".repeat(64 * 1024)))?;
        append_canonical_message(&aggregator, &session, messages.len(), &message).await?;
        messages.push(message);
    }
    let observed = observe(&aggregator, &session).await?;
    let before_bytes = observed.retained_bytes;
    let current = vec![
        messages[0].clone(),
        messages.pop().ok_or("retained answer")?,
    ];
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        &current,
    )
    .ok_or("compaction snapshot")?;
    aggregator.store().append_if_absent(snapshot).await?;
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(observed.canonical_frames.len(), 1);
    assert!(
        observed.retained_bytes < before_bytes / 4,
        "removed history descriptors must stop consuming the retained-byte budget"
    );
    let queries = store.query_count.load(Ordering::SeqCst);
    assert!(
        runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observe(&aggregator, &session).await?,
            &BTreeSet::new(),
            &current
        )
        .is_none()
    );
    assert_eq!(store.query_count.load(Ordering::SeqCst), queries);
    store
        .append_if_absent(applied("post-compaction-notice", &session, 10, 21))
        .await?;
    assert!(
        observe(&aggregator, &session)
            .await?
            .attempts
            .contains(&attempt(10, 21))
    );
    assert_eq!(store.query_count.load(Ordering::SeqCst), queries + 1);
    Ok(())
}

#[tokio::test]
async fn whole_payload_redaction_preserves_snapshot_coalescing_and_changed_notice_detection()
-> ConsoleLogResult<()> {
    struct HidePayload;
    impl ConsoleVisibilityPolicy for HidePayload {
        fn redact_payload(&self, _: &NewConsoleFrame) -> Option<Value> {
            Some(json!({ "redacted": true }))
        }
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("whole-payload-redaction.sqlite");
    let session = SessionId::new();
    let original = Message::SystemNotice(notice(&session, 10, 20));
    {
        let aggregator = MetaConsoleAggregator::new(Arc::new(SqliteConsoleLogStore::open(&path)?));
        let snapshot = runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observe(&aggregator, &session).await?,
            &BTreeSet::new(),
            std::slice::from_ref(&original),
        )
        .ok_or("initial snapshot")?;
        let stored =
            append_and_emit_with_policy(&aggregator.inner, snapshot, Arc::new(HidePayload))
                .await?
                .frame;
        assert_eq!(stored.payload, json!({ "redacted": true }));
        assert!(!serde_json::to_string(&stored)?.contains("Exact boundary notice."));
    }
    let aggregator = MetaConsoleAggregator::new(Arc::new(SqliteConsoleLogStore::open(&path)?));
    let observation = observe(&aggregator, &session).await?;
    assert!(
        runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observation,
            &BTreeSet::new(),
            std::slice::from_ref(&original)
        )
        .is_none()
    );
    let mut changed = notice(&session, 10, 20);
    changed.body = Some("Changed private body, same exact origin.".into());
    assert!(
        runtime_notice_snapshot_frame(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observation,
            &BTreeSet::new(),
            &[Message::SystemNotice(changed)]
        )
        .is_some(),
        "redaction may hide text but must not hide a canonical image change from the producer"
    );
    Ok(())
}

#[tokio::test]
async fn pruned_history_restoration_recovers_original_id_at_a_new_coordinate()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("Restore this exact canonical occurrence.")?;
    let original = append_canonical_message(&aggregator, &session, 10, &answer)
        .await?
        .remove(0);
    let observation = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observation,
        &BTreeSet::new(),
        std::slice::from_ref(&durable),
    )
    .ok_or("removal snapshot")?;
    aggregator.store().append_if_absent(snapshot).await?;
    let mut observation = observe(&aggregator, &session).await?;
    assert!(observation.canonical_frames.is_empty());
    let current = [durable, answer];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observation,
        &current,
        None,
    )
    .await?;
    let restored = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observation,
        &BTreeSet::new(),
        &current,
    )
    .ok_or("moved restoration")?;
    assert_eq!(
        restored.payload["history_positions"],
        json!([
            { "frame_id": original.id, "source_cursor": format!("{session}:1") }
        ])
    );
    Ok(())
}

#[tokio::test]
async fn oversized_descriptor_cache_keeps_frontier_and_exact_attempts() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    store
        .append_if_absent(applied("anchor", &session, 10, 20))
        .await?;
    let mut observation = observe(&aggregator, &session).await?;
    let messages = vec![Message::SystemNotice(notice(&session, 10, 20))];
    observation.verified_history_digest = Some(history_image_digest(&messages));
    observation.verified_relevant_frontier = observation.relevant_frontier;
    // Exercise the actual byte-cap branch without thousands of fixtures.
    observation.retained_bytes = INDEX_BUDGET + 1;
    cache_notice_observation(
        &aggregator.inner,
        (RUNTIME.into(), IDENTITY.into(), session.to_string()),
        &observation,
    );
    let queries = store.query_count.load(Ordering::SeqCst);
    let cached = observe(&aggregator, &session).await?;
    assert_eq!(cached.observed_through, observation.observed_through);
    assert_eq!(store.query_count.load(Ordering::SeqCst), queries);
    assert!(!cached.history_index_complete);
    assert!(cached.canonical_frames.is_empty());
    assert_eq!(
        cached.attempts,
        BTreeSet::from([attempt(10, 20)]),
        "settlement lookup must retain exact attempts"
    );
    assert!(observation_verifies_history(&cached, &messages));
    store
        .append_if_absent(applied("new-after-cap", &session, 11, 21))
        .await?;
    let changed = observe(&aggregator, &session).await?;
    assert_eq!(store.query_count.load(Ordering::SeqCst), queries + 1);
    assert!(
        !observation_verifies_history(&changed, &messages),
        "new notice requires complete reconstruction"
    );
    let rebuilt = observe_runtime_notice_attempts_with_cache(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        false,
    )
    .await?;
    assert!(rebuilt.history_index_complete);
    assert_eq!(
        rebuilt.attempts,
        BTreeSet::from([attempt(10, 20), attempt(11, 21)])
    );
    Ok(())
}

#[tokio::test]
async fn restored_repeated_rows_keep_numeric_source_order_after_pruning() -> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let answer = assistant_message("Repeated exact canonical answer.")?;
    let mut original = Vec::new();
    for offset in [30, 10, 20] {
        original.push(
            append_canonical_message(&aggregator, &session, offset, &answer)
                .await?
                .remove(0),
        );
    }
    let observed = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observed,
        &BTreeSet::new(),
        std::slice::from_ref(&durable),
    )
    .ok_or("removal")?;
    aggregator.store().append_if_absent(snapshot).await?;
    let mut observed = observe(&aggregator, &session).await?;
    assert!(observed.canonical_frames.is_empty());
    let current = [durable.clone(), answer.clone(), durable, answer];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &current,
        None,
    )
    .await?;
    let positions =
        current_history_positions(RUNTIME, IDENTITY, &session.to_string(), &observed, &current);
    assert_eq!(
        positions,
        vec![
            json!({"frame_id":original[1].id,"source_cursor":format!("{session}:1")}),
            json!({"frame_id":original[2].id,"source_cursor":format!("{session}:3")}),
        ]
    );
    assert_eq!(
        observed.canonical_frames.len(),
        2,
        "recovery retains only needed occurrences"
    );
    Ok(())
}

#[tokio::test]
async fn overflow_frontier_invalidates_when_a_known_attempt_settles() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator
        .store()
        .append_if_absent(applied("pending", &session, 10, 20))
        .await?;
    let mut observation = observe(&aggregator, &session).await?;
    observation.verified_history_digest = Some(history_image_digest(&[]));
    observation.verified_relevant_frontier = observation.relevant_frontier;
    observation.verified_settled_digest = Some(settled_attempts_digest(&BTreeSet::new()));
    observation.retained_bytes = INDEX_BUDGET + 1;
    cache_notice_observation(
        &aggregator.inner,
        (RUNTIME.into(), IDENTITY.into(), session.to_string()),
        &observation,
    );
    let before = observe(&aggregator, &session).await?;
    assert!(observation_verifies_history(&before, &[]));
    assert!(reuse_verified_history_image(&before, &[], &BTreeSet::new()));
    let settled = BTreeSet::from([(
        uuid::Uuid::from_u128(10).to_string(),
        uuid::Uuid::from_u128(20).to_string(),
    )]);
    assert!(
        !reuse_verified_history_image(&before, &[], &settled),
        "the actual production reuse gate must reject changed settlement with unchanged history"
    );
    aggregator
        .store()
        .append_if_absent(frame("terminal", &session, "run_completed", json!({})))
        .await?;
    let after = observe(&aggregator, &session).await?;
    assert!(
        observation_verifies_history(&after, &[]),
        "ordinary terminal rows must not invalidate unchanged notice images"
    );
    assert_eq!(after.attempts, BTreeSet::from([attempt(10, 20)]));
    assert!(reuse_verified_history_image(&after, &[], &BTreeSet::new()));
    assert!(!reuse_verified_history_image(&after, &[], &settled));
    Ok(())
}

#[tokio::test]
async fn restored_tool_result_occurrences_survive_changed_numeric_subindices()
-> ConsoleLogResult<()> {
    let aggregator = MetaConsoleAggregator::in_memory();
    let session = SessionId::new();
    let repeated = json!({"tool_use_id":"same-tool","content":"Exact result.","is_error":false});
    let results: Vec<_> = (0..11).map(|index| if [2,10].contains(&index) { repeated.clone() }
        else { json!({"tool_use_id":format!("other-{index}"),"content":"Other result.","is_error":false}) }).collect();
    let old: Message = serde_json::from_value(json!({"role":"tool_results","results":results,
        "created_at":"1970-01-01T00:00:00.100Z"}))?;
    let projected = frames_from_session_history_message_with_namespace(
        RUNTIME,
        IDENTITY,
        "",
        &session.to_string(),
        10,
        serde_json::to_value(old)?,
    );
    let mut originals = Vec::new();
    for index in [10, 2] {
        originals.push(
            aggregator
                .store()
                .append_if_absent(projected[index].clone())
                .await?
                .frame,
        );
    }
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let observation = observe(&aggregator, &session).await?;
    let snapshot = runtime_notice_snapshot_frame(
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &observation,
        &BTreeSet::new(),
        std::slice::from_ref(&durable),
    )
    .ok_or("removed results")?;
    aggregator.store().append_if_absent(snapshot).await?;
    let mut observation = observe(&aggregator, &session).await?;
    let rewritten: Message = serde_json::from_value(json!({"role":"tool_results",
        "results":[repeated.clone(),repeated],"created_at":"1970-01-01T00:00:00.100Z"}))?;
    let current = [durable, rewritten];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observation,
        &current,
        None,
    )
    .await?;
    assert_eq!(
        current_history_positions(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &observation,
            &current
        ),
        vec![
            json!({"frame_id":originals[1].id,"source_cursor":format!("{session}:1:0")}),
            json!({"frame_id":originals[0].id,"source_cursor":format!("{session}:1:1")}),
        ]
    );
    Ok(())
}

#[test]
fn typed_compaction_summary_never_projects_as_a_human_history_row() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let summary = Message::User(meerkat_core::types::UserMessage::compaction_summary(
        "Retained exact context.",
    ));
    let ordinary = Message::User(meerkat_core::types::UserMessage::text(
        "Retained exact context.",
    ));
    assert!(
        frames_from_session_history_message(
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            0,
            serde_json::to_value(summary)?
        )
        .is_empty()
    );
    let conversational =
        current_history_projection(RUNTIME, IDENTITY, &session.to_string(), &[ordinary]);
    assert_eq!(
        conversational
            .first()
            .ok_or("conversational user history row missing")?
            .kind,
        "user_input"
    );
    Ok(())
}

#[tokio::test]
async fn restoration_search_reuses_negative_frontier_and_rechecks_new_rows_and_requests()
-> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let a = assistant_message("Missing canonical A.")?;
    let b = assistant_message("Previously removed B.")?;
    let original_b = append_canonical_message(&aggregator, &session, 20, &b)
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    store
        .append_if_absent(applied("search-anchor", &session, 10, 20))
        .await?;
    let mut observed = observe(&aggregator, &session).await?;
    observed.full_history_positions = true;
    observed.canonical_frames.clear();
    observed.retained_bytes = 0;
    let missing = [a.clone()];
    let before = store.query_count.load(Ordering::SeqCst);
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &missing,
        None,
    )
    .await?;
    assert_eq!(store.query_count.load(Ordering::SeqCst), before + 1);
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &missing,
        None,
    )
    .await?;
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        before + 1,
        "same missing row must not rescan the old log"
    );
    let frontier = observed.observed_through;
    let late_a = append_canonical_message(&aggregator, &session, 30, &a)
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    observed.observed_through = late_a
        .cursor
        .seq()
        .ok_or("stored row missing console sequence")?;
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &missing,
        None,
    )
    .await?;
    assert_eq!(
        store
            .query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .last(),
        Some(&Some(frontier)),
        "later candidates are read from the searched frontier"
    );
    assert!(
        observed
            .canonical_frames
            .iter()
            .any(|row| row.id == late_a.id)
    );
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &[a, b],
        None,
    )
    .await?;
    assert_eq!(
        store
            .query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .last(),
        Some(&None),
        "a different restoration request must search old evidence again"
    );
    assert!(
        observed
            .canonical_frames
            .iter()
            .any(|row| row.id == original_b.id)
    );
    Ok(())
}

#[tokio::test]
async fn failed_restoration_search_does_not_cache_partial_absence() -> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    store
        .append_if_absent(applied("failure-anchor", &session, 10, 20))
        .await?;
    let mut observed = observe(&aggregator, &session).await?;
    observed.full_history_positions = true;
    let current = [assistant_message("Not previously stored.")?];
    let before = store.query_count.load(Ordering::SeqCst);
    store.fail_query.store(before + 1, Ordering::SeqCst);
    assert!(
        restore_current_history_frames(
            &aggregator.inner,
            RUNTIME,
            IDENTITY,
            &session.to_string(),
            &mut observed,
            &current,
            None
        )
        .await
        .is_err()
    );
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &current,
        None,
    )
    .await?;
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        before + 2,
        "failed search must be retried"
    );
    assert_eq!(
        store
            .query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .last(),
        Some(&None)
    );
    Ok(())
}

fn backfill_test_page(
    session: &SessionId,
    messages: &[Message],
) -> meerkat_core::service::SessionHistoryPage {
    meerkat_core::service::SessionHistoryPage::from_messages(
        session.clone(),
        messages,
        meerkat_core::service::SessionHistoryQuery::default(),
    )
}

fn script_backfill_pages(
    service: &super::tests::DelayedHistorySessionService,
    pages: impl IntoIterator<Item = Option<meerkat_core::service::SessionHistoryPage>>,
) {
    service.script_history(
        pages
            .into_iter()
            .map(|page| super::tests::ScriptedHistoryRead { page, gate: None }),
    );
}

fn captured_backfill_test_provenance(
    entry: &RuntimeEntry,
    record: &ConsoleIdentityRecord,
) -> ConsoleFrameMemberProvenance {
    // Capture the target's member context so query counts isolate history
    // restoration from the separate legacy provenance recovery path.
    let mob_id = entry.runtime.handle().mob_id().to_string();
    ConsoleFrameMemberProvenance {
        identity: record.clone(),
        member: ConsoleMember {
            agent_identity: record.runtime_member_id.clone(),
            role: "worker".into(),
            state: "running".into(),
            model_capabilities: Default::default(),
            runtime_mode: None,
            session_id: record.session_id.clone(),
            wired_to: record.topology_peers.clone(),
            labels: record.labels.clone(),
            progress: None,
        },
        primary_mob_id: mob_id.clone(),
        source_mob_id: mob_id,
        lineage: Vec::new(),
    }
}

fn force_frontier_only_cache(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
) -> ConsoleLogResult<()> {
    let key = (
        RUNTIME.to_string(),
        IDENTITY.to_string(),
        session.to_string(),
    );
    let mut observed = aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?
        .entries
        .get(&key)
        .ok_or("verified observation missing from cache")?
        .clone();
    // Exercise the production cap branch with a scoped cache fixture. No global
    // limit override or several thousand synthetic descriptors are needed.
    observed.retained_bytes = INDEX_BUDGET + 1;
    cache_notice_observation(&aggregator.inner, key, &observed);
    Ok(())
}

#[tokio::test]
async fn production_backfill_reuses_overcap_image_and_rebuilds_changed_image_before_publication()
-> ConsoleLogResult<()> {
    let (_temp, runtime, service) = super::tests::build_stress_runtime(0, Duration::ZERO).await;
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let mut entry = super::tests::runtime_entry_for_test(RUNTIME, &runtime);
    entry.identity_namespace.clear();
    let mut record = super::tests::identity_record_for_test(IDENTITY);
    record.runtime_key = RUNTIME.into();
    record.session_id = Some(session.to_string());
    let target = SessionBackfillTarget {
        assistant_refresh: AssistantHistoryRefreshReason::Recovery,
        provenance: Some(captured_backfill_test_provenance(&entry, &record)),
        entry: entry.clone(),
        record,
        session_id: session.to_string(),
    };
    aggregator
        .inner
        .runtimes
        .write()
        .map_err(|_| std::io::Error::other("runtime registration lock poisoned"))?
        .insert(RUNTIME.into(), entry);
    let durable = Message::SystemNotice(notice(&session, 10, 20));
    let a = assistant_message("Restored owner answer.")?;
    let original = append_canonical_message(&aggregator, &session, 10, &a)
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    append_canonical_message(&aggregator, &session, 11, &durable).await?;
    store
        .record_source_watermark(
            &session_history_watermark_runtime_key(RUNTIME, &session.to_string()),
            ConsoleFrameSourceKind::SessionHistory,
            &format_session_history_watermark(&session.to_string(), 2, 0),
        )
        .await?;
    let summary = Message::User(meerkat_core::types::UserMessage::compaction_summary(
        "Compacted owner context.",
    ));
    let current = [summary.clone(), durable.clone()];
    script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    observe(&aggregator, &session).await?;
    force_frontier_only_cache(&aggregator, &session)?;
    let queries = store.query_count.load(Ordering::SeqCst);
    let reads = service.read_calls();
    let before = store.inner.latest_cursor().await?;
    script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    assert_eq!(
        service.read_calls(),
        reads + 1,
        "verified frontier uses one owner history read"
    );
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        queries,
        "verified frontier does not reconstruct the timeline"
    );
    assert_eq!(
        store.inner.latest_cursor().await?,
        before,
        "unchanged image does not republish a snapshot"
    );
    // The real ephemeral runtime reports no durable settlement. Seed an old
    // verified settlement image to ensure its changed owner answer, with the
    // exact same history, forces the production rebuild-and-reread branch.
    {
        let key = (
            RUNTIME.to_string(),
            IDENTITY.to_string(),
            session.to_string(),
        );
        let mut cached = aggregator
            .inner
            .notice_observations
            .lock()
            .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?;
        cached
            .entries
            .get_mut(&key)
            .ok_or("verified observation missing from cache")?
            .verified_settled_digest = Some(settled_attempts_digest(&BTreeSet::from([(
            uuid::Uuid::from_u128(10).to_string(),
            uuid::Uuid::from_u128(20).to_string(),
        )])));
    }
    script_backfill_pages(
        &service,
        [
            Some(backfill_test_page(&session, &current)),
            Some(backfill_test_page(&session, &current)),
        ],
    );
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    assert_eq!(
        service.read_calls(),
        reads + 3,
        "fresh owner settlement invalidates even an unchanged history image"
    );
    assert_eq!(
        store.inner.latest_cursor().await?,
        before,
        "settlement cache invalidation does not manufacture a new snapshot"
    );
    force_frontier_only_cache(&aggregator, &session)?;
    let mut abandoned = notice(&session, 10, 20);
    abandoned.body = Some("First read must never be published.".into());
    let mut final_notice = notice(&session, 10, 20);
    final_notice.body = Some("Fresh owner image after complete reconstruction.".into());
    let final_image = [summary, a, Message::SystemNotice(final_notice)];
    script_backfill_pages(
        &service,
        [
            Some(backfill_test_page(
                &session,
                &[Message::SystemNotice(abandoned.clone())],
            )),
            None,
        ],
    );
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    let failed_rows = store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 100,
            ..Default::default()
        })
        .await?
        .frames;
    assert_eq!(
        failed_rows
            .iter()
            .filter(|row| row.kind == "runtime_notice_snapshot")
            .count(),
        1,
        "a failed fresh read after rebuilding cannot publish the abandoned image"
    );
    assert!(
        failed_rows
            .iter()
            .any(|row| row.kind == "replay_unavailable")
    );
    force_frontier_only_cache(&aggregator, &session)?;
    script_backfill_pages(
        &service,
        [
            Some(backfill_test_page(
                &session,
                &[Message::SystemNotice(abandoned)],
            )),
            Some(backfill_test_page(&session, &final_image)),
        ],
    );
    backfill_one_session_history(aggregator.inner.clone(), target, true).await?;
    assert_eq!(
        service.read_calls(),
        reads + 7,
        "both failed and successful changed images rebuild then obtain a fresh owner read"
    );
    let rows = store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 100,
            ..Default::default()
        })
        .await?
        .frames;
    let snapshots: Vec<_> = rows
        .iter()
        .filter(|row| row.kind == "runtime_notice_snapshot")
        .collect();
    assert_eq!(snapshots.len(), 2);
    let latest = snapshots.last().ok_or("fresh snapshot missing")?;
    assert_eq!(
        latest.payload["notices"][0]["message"]["body"],
        "Fresh owner image after complete reconstruction."
    );
    assert!(
        latest.payload["history_positions"]
            .as_array()
            .ok_or("snapshot missing full history position array")?
            .iter()
            .any(|position| position["frame_id"] == original.id
                && position["source_cursor"] == format!("{session}:1"))
    );
    assert!(
        rows.iter().any(|row| row.kind == "system_notice"
            && row.payload["message"]["body"]
                == "Fresh owner image after complete reconstruction."
            && row.source.source_cursor.as_deref() == Some(format!("{session}:2").as_str())),
        "ordinary suffix backfill still appends the fresh owner notice"
    );
    assert!(
        !rows.iter().any(|row| row.kind == "user_input"),
        "typed summary is never projected as a human message"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

#[tokio::test]
async fn restoration_frontier_invalidates_when_candidate_multiplicity_or_reservations_change()
-> ConsoleLogResult<()> {
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let answer = assistant_message("Equal repeated answer.")?;
    let first = append_canonical_message(&aggregator, &session, 10, &answer)
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    let second = append_canonical_message(&aggregator, &session, 20, &answer)
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    store
        .append_if_absent(applied("reservation-anchor", &session, 10, 20))
        .await?;
    let mut observed = observe(&aggregator, &session).await?;
    observed.full_history_positions = true;
    let current = [answer.clone(), answer.clone(), answer.clone()];
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &current,
        None,
    )
    .await?;
    let searched = store.query_count.load(Ordering::SeqCst);
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &current,
        None,
    )
    .await?;
    assert_eq!(store.query_count.load(Ordering::SeqCst), searched);
    observed.canonical_frames.retain(|row| row.id != first.id);
    // Still one unmatched occurrence, but a different reservation set now
    // leaves the original frame eligible within the previously searched prefix.
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &[answer.clone(), answer.clone()],
        None,
    )
    .await?;
    assert_eq!(
        store
            .query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .last(),
        Some(&None)
    );
    assert!(
        observed
            .canonical_frames
            .iter()
            .any(|row| row.id == first.id)
    );
    assert!(
        observed
            .canonical_frames
            .iter()
            .any(|row| row.id == second.id)
    );
    let before = store.query_count.load(Ordering::SeqCst);
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &[answer.clone(), answer.clone(), answer.clone(), answer],
        None,
    )
    .await?;
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        before + 1,
        "new unmatched multiplicity rechecks historical candidates"
    );
    assert_eq!(
        store
            .query_afters
            .lock()
            .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
            .last(),
        Some(&None)
    );
    Ok(())
}

#[tokio::test]
async fn production_backfill_caches_missing_rows_and_skips_sessions_without_notice_images()
-> ConsoleLogResult<()> {
    let (_temp, runtime, service) = super::tests::build_stress_runtime(0, Duration::ZERO).await;
    let session = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let mut entry = super::tests::runtime_entry_for_test(RUNTIME, &runtime);
    entry.identity_namespace.clear();
    entry.visibility_policy = Arc::new(RedactNoticeAndHistory);
    let mut record = super::tests::identity_record_for_test(IDENTITY);
    record.runtime_key = RUNTIME.into();
    record.session_id = Some(session.to_string());
    let target = SessionBackfillTarget {
        assistant_refresh: AssistantHistoryRefreshReason::Recovery,
        provenance: Some(captured_backfill_test_provenance(&entry, &record)),
        entry: entry.clone(),
        record,
        session_id: session.to_string(),
    };
    aggregator
        .inner
        .runtimes
        .write()
        .map_err(|_| std::io::Error::other("runtime registration lock poisoned"))?
        .insert(RUNTIME.into(), entry);
    let summary = Message::User(meerkat_core::types::UserMessage::compaction_summary(
        "Context from runtime.",
    ));
    let missing = assistant_message("Not previously emitted at any coordinate.")?;
    let current = [summary, missing];
    store
        .append_if_absent(frame(
            "no-notice-anchor",
            &session,
            "run_completed",
            json!({}),
        ))
        .await?;
    let mut observed = observe(&aggregator, &session).await?;
    observed.full_history_positions = true;
    cache_notice_observation(
        &aggregator.inner,
        (RUNTIME.into(), IDENTITY.into(), session.to_string()),
        &observed,
    );
    store
        .record_source_watermark(
            &session_history_watermark_runtime_key(RUNTIME, &session.to_string()),
            ConsoleFrameSourceKind::SessionHistory,
            &format_session_history_watermark(&session.to_string(), 2, 0),
        )
        .await?;
    let queries = store.query_count.load(Ordering::SeqCst);
    script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        queries,
        "no possible notice snapshot needs no restoration search"
    );
    store
        .append_if_absent(applied("now-has-notice", &session, 10, 20))
        .await?;
    script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    observe(&aggregator, &session).await?;
    // The emitted snapshot is a new stored row. One suffix query may advance
    // the prior negative frontier across it, then no old scan is repeated.
    script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
    backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    let queries = store.query_count.load(Ordering::SeqCst);
    for _ in 0..3 {
        script_backfill_pages(&service, [Some(backfill_test_page(&session, &current))]);
        backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    }
    assert_eq!(
        store.query_count.load(Ordering::SeqCst),
        queries,
        "unchanged missing canonical row reuses successful search after policy-filtered publication"
    );
    let rows = store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 100,
            ..Default::default()
        })
        .await?
        .frames;
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == "runtime_notice_snapshot")
            .count(),
        1
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

#[tokio::test]
async fn restoration_search_is_session_scoped_and_store_reset_invalidates_its_frontier()
-> ConsoleLogResult<()> {
    let session = SessionId::new();
    let foreign = SessionId::new();
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let current = [assistant_message("Identical bytes across sessions.")?];
    append_canonical_message(&aggregator, &foreign, 10, &current[0]).await?;
    store
        .append_if_absent(applied("session-anchor", &session, 10, 20))
        .await?;
    let mut observed = observe(&aggregator, &session).await?;
    observed.full_history_positions = true;
    restore_current_history_frames(
        &aggregator.inner,
        RUNTIME,
        IDENTITY,
        &session.to_string(),
        &mut observed,
        &current,
        None,
    )
    .await?;
    assert!(
        observed.canonical_frames.is_empty(),
        "foreign equal-content history is not restoration evidence"
    );
    assert!(observed.restoration_search.is_some());
    cache_notice_observation(
        &aggregator.inner,
        (RUNTIME.into(), IDENTITY.into(), session.to_string()),
        &observed,
    );
    store.clear_frames().await?;
    let original = append_canonical_message(&aggregator, &session, 10, &current[0])
        .await?
        .into_iter()
        .next()
        .ok_or("canonical fixture row missing")?;
    store
        .append_if_absent(applied("replacement-anchor", &session, 10, 20))
        .await?;
    let after_reset = observe(&aggregator, &session).await?;
    assert!(
        after_reset.restoration_search.is_none(),
        "the old durable anchor invalidates the cached search even at an equal cursor"
    );
    assert!(
        after_reset
            .canonical_frames
            .iter()
            .any(|row| row.id == original.id)
    );
    Ok(())
}

const BLOCK_MESSAGE: &str = "0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c4d";

/// A row of a streamed block compaction can remove.
fn block_row(key: &str, session: &SessionId, kind: &str, sequence: u64) -> NewConsoleFrame {
    frame(
        key,
        session,
        kind,
        json!({
            "delta": "chunk ",
            "content": "chunk chunk chunk ",
            "assistant_message_id": BLOCK_MESSAGE,
            "source_sequence": sequence,
        }),
    )
}

fn reads_since(store: &ObservedStore, from: usize) -> ConsoleLogResult<Vec<Option<u64>>> {
    Ok(store
        .query_afters
        .lock()
        .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?[from..]
        .to_vec())
}

fn reads_so_far(store: &ObservedStore) -> ConsoleLogResult<usize> {
    Ok(store
        .query_afters
        .lock()
        .map_err(|_| std::io::Error::other("query cursor log lock poisoned"))?
        .len())
}

/// A streamed delta row goes once its block's complete row is stored, so a
/// row that stays anchors the cache when there is one, and a refresh after
/// the compaction reuses the cached scan instead of reading the identity's
/// rows from the first.
#[tokio::test]
async fn the_frontier_anchor_never_lands_on_a_delta_row() -> ConsoleLogResult<()> {
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let session = SessionId::new();
    let block = |key: &str, kind: &str, sequence: u64| block_row(key, &session, kind, sequence);
    let start = store
        .append_if_absent(frame("run-start", &session, "run_started", json!({})))
        .await?
        .frame;
    let first = store
        .append_if_absent(block("delta-0", "text_delta", 1))
        .await?
        .frame;
    store
        .append_if_absent(block("delta-1", "text_delta", 2))
        .await?;
    store
        .append_if_absent(block("delta-2", "text_delta", 3))
        .await?;
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        observed.frontier_anchor,
        Some((start.dedupe_key, start.id)),
        "the newest rows are deltas: the anchor is the newest row that stays"
    );

    let complete = store
        .append_if_absent(block("complete", "text_complete", 4))
        .await?
        .frame;
    let complete_anchor = Some((complete.dedupe_key, complete.id));
    let removed = store
        .inner
        .compact_message_deltas(&ConsoleDeltaCompaction::new(
            RUNTIME,
            IDENTITY,
            ConsoleDeltaKind::Text,
            BLOCK_MESSAGE,
            first.cursor,
            complete.cursor,
        ))
        .await?;
    // The first delta row stays and holds the block's place.
    assert_eq!(removed, 2);
    let reads_before = reads_so_far(&store)?;
    let refreshed = observe(&aggregator, &session).await?;
    let refresh_reads = reads_since(&store, reads_before)?;
    assert!(
        !refresh_reads.is_empty() && refresh_reads.iter().all(Option::is_some),
        "a refresh reads past the cached cursor, never from the first row: {refresh_reads:?}"
    );
    assert_eq!(refreshed.frontier_anchor, complete_anchor);
    Ok(())
}

/// A prefix of delta rows alone still anchors, on its newest row, so the
/// next observation reads only the new rows instead of the whole identity.
#[tokio::test]
async fn a_prefix_of_delta_rows_alone_anchors_on_its_newest_row() -> ConsoleLogResult<()> {
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let session = SessionId::new();
    let mut newest = None;
    for sequence in 1..=3 {
        newest = Some(
            store
                .append_if_absent(block_row(
                    &format!("delta-{sequence}"),
                    &session,
                    "text_delta",
                    sequence,
                ))
                .await?
                .frame,
        );
    }
    let newest = newest.ok_or("seeded a delta row")?;
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        observed.frontier_anchor,
        Some((newest.dedupe_key, newest.id))
    );
    store
        .append_if_absent(frame("run-start", &session, "run_started", json!({})))
        .await?;
    let reads_before = reads_so_far(&store)?;
    observe(&aggregator, &session).await?;
    let refresh_reads = reads_since(&store, reads_before)?;
    assert!(
        !refresh_reads.is_empty() && refresh_reads.iter().all(Option::is_some),
        "the refresh reads past the cached cursor: {refresh_reads:?}"
    );
    Ok(())
}

/// A registered runtime, a console log over an observed store, and the
/// session-history target of one session of it: what a row on a pass's
/// notice attempt reads starts from. The runtime has no member
/// ([`Self::new`]: the session is a row's own) or one
/// ([`Self::seated`]: the session is the one its member holds).
struct AttemptReadFixture {
    _temp: tempfile::TempDir,
    runtime: Arc<UnifiedRuntime>,
    service: super::tests::DelayedHistorySessionService,
    store: Arc<ObservedStore>,
    aggregator: MetaConsoleAggregator,
    session: SessionId,
    target: SessionBackfillTarget,
}

/// The member [`AttemptReadFixture::seated`] seats: the stress runtime's
/// first.
const SEATED: &str = "agent-0";

impl AttemptReadFixture {
    async fn new() -> ConsoleLogResult<Self> {
        let (temp, runtime, service) = super::tests::build_stress_runtime(0, Duration::ZERO).await;
        let session = SessionId::new();
        let store = Arc::new(ObservedStore::new(Vec::new(), None));
        let aggregator = MetaConsoleAggregator::new(store.clone());
        let target = Self::register(&aggregator, &runtime, &session)?;
        Ok(Self {
            _temp: temp,
            runtime,
            service,
            store,
            aggregator,
            session,
            target,
        })
    }

    /// [`Self::new`] over a runtime with one member: the target is that
    /// member's own, of the session it holds, as the registration's passes
    /// find it.
    async fn seated() -> ConsoleLogResult<Self> {
        let (temp, runtime, service) = super::tests::build_stress_runtime(1, Duration::ZERO).await;
        let store = Arc::new(ObservedStore::new(Vec::new(), None));
        let aggregator = MetaConsoleAggregator::new(store.clone());
        let mut entry = super::tests::runtime_entry_for_test(RUNTIME, &runtime);
        entry.identity_namespace.clear();
        aggregator
            .inner
            .runtimes
            .write()
            .map_err(|_| std::io::Error::other("runtime registration lock poisoned"))?
            .insert(RUNTIME.into(), entry);
        let target = Self::seated_target(&aggregator).await?;
        let session = SessionId::parse(&target.session_id)
            .map_err(|_| std::io::Error::other("the seated member's session id does not parse"))?;
        Ok(Self {
            _temp: temp,
            runtime,
            service,
            store,
            aggregator,
            session,
            target,
        })
    }

    /// The session-history target of the member [`SEATED`], once the
    /// registration's passes can find it.
    async fn seated_target(
        aggregator: &MetaConsoleAggregator,
    ) -> ConsoleLogResult<SessionBackfillTarget> {
        let found = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(target) =
                session_backfill_target_for_identity(&aggregator.inner, SEATED).await
            {
                return Ok(target);
            }
            if tokio::time::Instant::now() >= found {
                return Err("the seated member has no session-history target".into());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Register the runtime under the fixture's key, as a registration of
    /// its own, and answer the target of the session's pass under it.
    fn register(
        aggregator: &MetaConsoleAggregator,
        runtime: &UnifiedRuntime,
        session: &SessionId,
    ) -> ConsoleLogResult<SessionBackfillTarget> {
        let mut entry = super::tests::runtime_entry_for_test(RUNTIME, runtime);
        entry.identity_namespace.clear();
        let mut record = super::tests::identity_record_for_test(IDENTITY);
        record.runtime_key = RUNTIME.into();
        record.session_id = Some(session.to_string());
        let target = SessionBackfillTarget {
            assistant_refresh: AssistantHistoryRefreshReason::Recovery,
            provenance: Some(captured_backfill_test_provenance(&entry, &record)),
            entry: entry.clone(),
            record,
            session_id: session.to_string(),
        };
        aggregator
            .inner
            .runtimes
            .write()
            .map_err(|_| std::io::Error::other("runtime registration lock poisoned"))?
            .insert(RUNTIME.into(), entry);
        Ok(target)
    }

    /// Store the frames of `count` boundary appends of the session, each of
    /// a run and an input of its own, numbered from `first`: frames of the
    /// target's member, under the name its passes read them by.
    async fn append_attempts(&self, first: u128, count: u128) -> ConsoleLogResult<()> {
        for index in first..first + count {
            let mut frame = applied(
                &format!("applied-{index}"),
                &self.session,
                1_000_000 + index,
                2_000_000 + index,
            );
            frame.identity.clone_from(&self.target.record.identity);
            frame.conversation_id = Some(self.target.record.identity.clone());
            self.store.append_if_absent(frame).await?;
        }
        Ok(())
    }

    /// How many attempts the registration's passes keep as read finalized
    /// for the session; none when they keep nothing for it.
    fn kept(&self) -> Option<usize> {
        finalized_notice_attempts_kept(&self.aggregator.inner, RUNTIME, &self.session.to_string())
    }

    /// One discovery sweep of the registration, as its loop makes at each
    /// interval, and the end of the passes it asked for (a row reads what
    /// the sweep keeps, so a pass that does not end in time is not its
    /// failure).
    async fn sweep(&self) -> ConsoleLogResult<()> {
        backfill_session_history(
            self.aggregator.inner.clone(),
            RUNTIME.to_string(),
            false,
            AssistantHistoryRefreshReason::PositiveOnly,
        )
        .await?;
        let _ = tokio::time::timeout(
            Duration::from_secs(10),
            self.aggregator.history_backfill_converged(),
        )
        .await;
        Ok(())
    }

    /// Retire the member [`SEATED`] and wait until the roster lists it no
    /// more: the roster is what a sweep reads, so the retirement's own
    /// answer is not what the row waits on.
    async fn retire_member(&self) -> ConsoleLogResult<()> {
        let handle = self.runtime.mob_handle();
        let member = crate::member_comms_id::mob_member_id(SEATED);
        let _ = handle.retire(member.clone()).await;
        let unlisted = tokio::time::Instant::now() + Duration::from_secs(30);
        while handle
            .list_members_observation_snapshot()
            .await
            .iter()
            .any(|listed| listed.agent_identity == member)
        {
            if tokio::time::Instant::now() >= unlisted {
                return Err("the retired member is still listed".into());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok(())
    }

    /// One forced pass over the session, reading one history image.
    async fn pass(&self) -> ConsoleLogResult<()> {
        let history = [
            Message::User(meerkat_core::types::UserMessage::compaction_summary(
                "Context from runtime.",
            )),
            assistant_message("An answer the session holds.")?,
        ];
        script_backfill_pages(
            &self.service,
            [Some(backfill_test_page(&self.session, &history))],
        );
        backfill_one_session_history(self.aggregator.inner.clone(), self.target.clone(), true).await
    }

    /// How many attempts the passes so far asked the runtime about, in all.
    fn asked(&self) -> usize {
        crate::mob_handle_runtime::notice_attempt_reads::asked(&self.session.to_string())
            .iter()
            .sum()
    }

    /// The settled attempts the newest stored notice snapshot of the session
    /// names.
    async fn newest_snapshot_settled_attempts(&self) -> ConsoleLogResult<usize> {
        let mut newest = None;
        let mut after = None;
        loop {
            let page = self
                .store
                .inner
                .query_frames(ConsoleTimelineQuery {
                    after: after.clone(),
                    limit: 1_000,
                    ..Default::default()
                })
                .await?;
            let Some(last) = page.frames.last() else {
                break;
            };
            after = Some(last.cursor.clone());
            let full = page.frames.len() == 1_000;
            for frame in page.frames {
                if frame.kind == "runtime_notice_snapshot" {
                    newest = Some(frame);
                }
            }
            if !full {
                break;
            }
        }
        let newest = newest.ok_or("no notice snapshot is stored")?;
        Ok(newest.payload["settled_attempts"]
            .as_array()
            .ok_or("the notice snapshot names no settled attempts")?
            .len())
    }
}

/// A session's pass asks its runtime about every boundary append the
/// session's frames name (each answer is read from the runtime store, with
/// up to four store operations). An attempt whose input a pass read in a
/// terminal phase with its completion finalized can read no other way again,
/// so a later pass asks about it no more: what a pass reads follows the
/// attempts still open, not every append the session ever took. The settled
/// attempts a pass publishes stay whole.
#[tokio::test]
async fn a_pass_asks_once_about_a_notice_attempt_it_read_finalized() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 1_000;
    let fixture = AttemptReadFixture::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;

    fixture.pass().await?;
    let after_first = fixture.asked();
    assert_eq!(
        after_first, ATTEMPTS,
        "the first pass asks about every attempt, once"
    );
    assert_eq!(fixture.newest_snapshot_settled_attempts().await?, ATTEMPTS);

    fixture.pass().await?;
    let after_second = fixture.asked();
    assert_eq!(
        after_second - after_first,
        0,
        "a later pass asks about no attempt an earlier pass read finalized"
    );

    fixture.append_attempts(ATTEMPTS as u128, 1).await?;
    fixture.pass().await?;
    assert_eq!(
        fixture.asked() - after_second,
        1,
        "a new attempt is asked about, and it alone"
    );
    assert_eq!(
        fixture.newest_snapshot_settled_attempts().await?,
        ATTEMPTS + 1,
        "the published settled attempts hold the ones read earlier and the new one"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// An attempt that is settled only for now (its input waits in the queue
/// again, and a later run can take it up) is asked about by every pass.
#[tokio::test]
async fn a_pass_asks_again_about_a_notice_attempt_that_is_settled_only_for_now()
-> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    let fixture = AttemptReadFixture::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_requeued(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;

    fixture.pass().await?;
    fixture.pass().await?;
    assert_eq!(
        crate::mob_handle_runtime::notice_attempt_reads::asked(&fixture.session.to_string()),
        vec![ATTEMPTS, ATTEMPTS],
        "each pass asks about every attempt no pass read finalized"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// What a registration's passes read of its sessions' attempts goes with the
/// registration: the runtime registered next under the key may stand over
/// another store, so its first pass asks about every attempt.
#[tokio::test]
async fn a_new_registration_asks_about_every_notice_attempt_again() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    let mut fixture = AttemptReadFixture::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;

    fixture.aggregator.unregister_runtime(RUNTIME);
    fixture.target =
        AttemptReadFixture::register(&fixture.aggregator, &fixture.runtime, &fixture.session)?;
    fixture.pass().await?;
    assert_eq!(
        crate::mob_handle_runtime::notice_attempt_reads::asked(&fixture.session.to_string()),
        vec![ATTEMPTS, ATTEMPTS],
        "the registration that follows reads every attempt for itself"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// Once a session's last boundary append has been read finalized, the
/// passes that follow (a sweep's, a re-drive's, a person's read) ask the
/// runtime about none of its attempts: over any number of passes each
/// attempt is asked about once, so the reads of the runtime store for a
/// session's appends end with its appends, at four operations for each at
/// most.
#[tokio::test]
async fn the_attempt_reads_of_a_session_end_with_its_last_append() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 50;
    let fixture = AttemptReadFixture::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;

    for _ in 0..6 {
        fixture.pass().await?;
    }
    assert_eq!(
        fixture.asked(),
        ATTEMPTS,
        "six passes ask about each attempt once, in all"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A registration can end between a pass's read of its attempts and the
/// keeping of what that read found finalized. What the pass keeps then is
/// dropped with the registration all the same: the pass keeps it while it
/// holds what the registration's end takes to drop, so the end drops after
/// the pass kept, never before.
#[tokio::test]
async fn what_a_pass_keeps_while_its_registration_ends_is_dropped_with_it() -> ConsoleLogResult<()>
{
    const ATTEMPTS: usize = 3;
    let fixture = AttemptReadFixture::new().await?;
    let session = fixture.session.to_string();
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&session);
    fixture.append_attempts(0, ATTEMPTS as u128).await?;

    // The registration ends on another thread while the pass is about to
    // keep: its registry entry goes first, and what is kept under its key
    // after. The pass waits for the first, and leaves the second the time
    // it takes where nothing holds it back.
    let aggregator = fixture.aggregator.clone();
    let runtime = tokio::runtime::Handle::current();
    let (ended, ending) = std::sync::mpsc::channel();
    super::finalized_attempt_keeps::before_next_keep(&session, move || {
        let unregistered = aggregator.clone();
        let end = std::thread::spawn(move || {
            let _runtime = runtime.enter();
            unregistered.unregister_runtime(RUNTIME);
        });
        let registry_left = std::time::Instant::now() + Duration::from_secs(10);
        while aggregator
            .inner
            .runtimes
            .read()
            .is_ok_and(|entries| entries.contains_key(RUNTIME))
            && std::time::Instant::now() < registry_left
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(200));
        let _ = ended.send(end);
    });
    fixture.pass().await?;
    let end = ending
        .try_recv()
        .map_err(|_| std::io::Error::other("the pass kept nothing: its hold was not reached"))?;
    end.join()
        .map_err(|_| std::io::Error::other("the thread that ended the registration panicked"))?;
    assert_eq!(
        fixture.kept(),
        None,
        "nothing is kept for the registration that ended"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// What a registration's passes keep of a session's attempts stays while a
/// member of the registration holds the session, and goes at the first
/// discovery sweep after its member is retired: no pass reads the session
/// again, so nothing else would ever drop it.
#[tokio::test]
async fn a_retired_members_session_keeps_no_attempt_reads() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    let fixture = AttemptReadFixture::seated().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    fixture.sweep().await?;
    assert_eq!(
        fixture.kept(),
        Some(ATTEMPTS),
        "kept over a sweep while its member holds the session"
    );

    fixture.retire_member().await?;
    fixture.sweep().await?;
    assert_eq!(
        fixture.kept(),
        None,
        "dropped at the sweep after its member was retired"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A member seated again holds another session (as a reset leaves it): what
/// was kept of the session it held before goes at the next discovery sweep.
#[tokio::test]
async fn a_member_seated_again_keeps_no_attempt_reads_of_its_earlier_session()
-> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    let mut fixture = AttemptReadFixture::seated().await?;
    let earlier = fixture.session.clone();
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&earlier.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    assert_eq!(fixture.kept(), Some(ATTEMPTS));

    fixture.retire_member().await?;
    fixture
        .runtime
        .spawn(meerkat_mob::SpawnMemberSpec::from_wire(
            "worker".to_string(),
            SEATED.to_string(),
            Some(format!("You are {SEATED}.").into()),
            None,
            None,
        ))
        .await
        .map_err(|error| {
            std::io::Error::other(format!("the member is not seated again: {error:?}"))
        })?;
    fixture.target = AttemptReadFixture::seated_target(&fixture.aggregator).await?;
    fixture.session = SessionId::parse(&fixture.target.session_id)
        .map_err(|_| std::io::Error::other("the seated member's session id does not parse"))?;
    assert_ne!(
        fixture.session, earlier,
        "the member seated again holds another session"
    );
    fixture.sweep().await?;
    assert_eq!(
        finalized_notice_attempts_kept(&fixture.aggregator.inner, RUNTIME, &earlier.to_string()),
        None,
        "the session the member held before is dropped at the sweep"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// Clearing the timeline's frames removes the frames every kept attempt was
/// read from: what the passes kept goes with them.
#[tokio::test]
async fn clearing_the_timeline_frames_keeps_no_attempt_reads() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    let fixture = AttemptReadFixture::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&fixture.session.to_string());
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    assert_eq!(fixture.kept(), Some(ATTEMPTS));

    fixture.aggregator.clear_timeline_frames().await?;
    assert_eq!(
        fixture.kept(),
        None,
        "nothing is kept of frames the log no longer holds"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The state a row's pass finds the session's member in.
type RefreshGate = assistant_history_refresh::AssistantHistoryRefreshGate;

/// A session whose committed boundary a durable runtime store answers
/// ([`Self::with_no_boundary_read`]: nothing answers it), the registration
/// its passes run under, and what those passes read: the session's
/// document, its member's status and the pages of its member's stored
/// frames.
///
/// The document is one image, the same at every read: an answer with an
/// identity of its own and a notice of the runtime. A pass is forced, and it
/// finds the member in the state the row names.
struct UnchangedSession {
    base: AttemptReadFixture,
    durable: Arc<dyn meerkat_runtime::RuntimeStore>,
    document: meerkat_core::service::SessionHistoryPage,
    status_reads: Arc<AtomicUsize>,
}

/// What some passes of a row read and stored.
#[derive(Debug, PartialEq, Eq)]
struct PassReads {
    /// Reads of the session's document.
    documents: usize,
    /// Reads of the member's status.
    statuses: usize,
    /// The cursor each page read from the console log started after.
    log_pages: Vec<Option<u64>>,
    /// The kind of each row stored.
    stored: Vec<String>,
}

impl UnchangedSession {
    async fn new() -> ConsoleLogResult<Self> {
        Self::over(true).await
    }

    /// The same session over a runtime that no durable runtime store
    /// answers for: nothing says where the session's committed boundary
    /// stands.
    async fn with_no_boundary_read() -> ConsoleLogResult<Self> {
        Self::over(false).await
    }

    async fn over(boundary_answered: bool) -> ConsoleLogResult<Self> {
        let durable: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let (temp, runtime, service) =
            super::tests::build_stress_runtime_with_durable_runtime_store(
                0,
                Duration::ZERO,
                boundary_answered.then(|| durable.clone()),
            )
            .await;
        let session = SessionId::new();
        if boundary_answered {
            super::tests::commit_fixture_session_boundary(
                durable.as_ref(),
                &session.to_string(),
                "committed",
            )
            .await;
        }
        let store = Arc::new(ObservedStore::new(Vec::new(), None));
        let aggregator = MetaConsoleAggregator::new(store.clone());
        let target = AttemptReadFixture::register(&aggregator, &runtime, &session)?;
        if target
            .entry
            .runtime
            .session_boundary_authority(&target.session_id)
            .await
            .is_some()
            != boundary_answered
        {
            return Err("the session's committed boundary is not read as the row needs it".into());
        }
        let answer: Message = serde_json::from_value(json!({
            "role": "block_assistant",
            "blocks": [{
                "block_type": "text",
                "data": { "text": "An answer the session holds." },
            }],
            "assistant_message_id": "0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c4e",
            "stop_reason": "end_turn",
            "created_at": "1970-01-01T00:00:00.100Z",
        }))?;
        // Built once: a message made again carries another creation time,
        // and is another document.
        let document = backfill_test_page(
            &session,
            &[
                Message::User(meerkat_core::types::UserMessage::compaction_summary(
                    "Context from runtime.",
                )),
                answer,
                Message::SystemNotice(notice(&session, 10, 20)),
            ],
        );
        Ok(Self {
            base: AttemptReadFixture {
                _temp: temp,
                runtime,
                service,
                store,
                aggregator,
                session,
                target,
            },
            durable,
            document,
            status_reads: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// One forced pass over the session, asked for `reason`, that finds the
    /// member in the state `gate` names when it reads the member's status.
    /// As the console's own status read, a pass that owes no settled read
    /// reads none, whatever state the member is in. If the pass reads the
    /// session's document it reads `document`; with none, that read fails.
    async fn run(
        &self,
        reason: AssistantHistoryRefreshReason,
        gate: RefreshGate,
        document: Option<meerkat_core::service::SessionHistoryPage>,
    ) -> ConsoleLogResult<()> {
        self.run_as(reason, true, gate, document).await
    }

    /// [`Self::run`], forced or not.
    async fn run_as(
        &self,
        reason: AssistantHistoryRefreshReason,
        forced: bool,
        gate: RefreshGate,
        document: Option<meerkat_core::service::SessionHistoryPage>,
    ) -> ConsoleLogResult<()> {
        script_backfill_pages(&self.base.service, [document]);
        let mut target = self.base.target.clone();
        target.assistant_refresh = reason;
        let status_reads = self.status_reads.clone();
        backfill_one_session_history_with_refresh_observer(
            self.base.aggregator.inner.clone(),
            target,
            forced,
            move |_, _, _, settled_read_owed| {
                let gate = if settled_read_owed {
                    status_reads.fetch_add(1, Ordering::SeqCst);
                    gate
                } else {
                    RefreshGate::PositiveOnly
                };
                Box::pin(std::future::ready(gate))
            },
        )
        .await
    }

    /// The pass a read of the member's newest timeline page asks: forced,
    /// and it owes the settled read.
    async fn pass(&self, gate: RefreshGate) -> ConsoleLogResult<()> {
        self.run(
            AssistantHistoryRefreshReason::Recovery,
            gate,
            Some(self.document.clone()),
        )
        .await
    }

    /// [`Self::pass`] with a commit of the session landing under it: after
    /// the pass read the session's committed boundary, and before its status
    /// read answers that the member is settled.
    async fn pass_a_commit_lands_under(&self) -> ConsoleLogResult<()> {
        script_backfill_pages(&self.base.service, [Some(self.document.clone())]);
        let status_reads = self.status_reads.clone();
        let durable = self.durable.clone();
        let session = self.base.session.to_string();
        backfill_one_session_history_with_refresh_observer(
            self.base.aggregator.inner.clone(),
            self.base.target.clone(),
            true,
            move |_, _, _, _| {
                status_reads.fetch_add(1, Ordering::SeqCst);
                let durable = durable.clone();
                let session = session.clone();
                Box::pin(async move {
                    super::tests::commit_fixture_session_boundary(
                        durable.as_ref(),
                        &session,
                        "landed under the pass",
                    )
                    .await;
                    RefreshGate::Settled
                })
            },
        )
        .await
    }

    /// An append of the session: its document holds one answer more, of the
    /// identity `answer`, and the session commits.
    async fn append_an_answer(&mut self, answer: &str) -> ConsoleLogResult<()> {
        let mut messages = self.document.messages.clone();
        messages.push(serde_json::from_value(json!({
            "role": "block_assistant",
            "blocks": [{
                "block_type": "text",
                "data": { "text": format!("An answer appended as {answer}.") },
            }],
            "assistant_message_id": answer,
            "stop_reason": "end_turn",
            "created_at": "1970-01-01T00:00:00.200Z",
        }))?);
        self.document = backfill_test_page(&self.base.session, &messages);
        super::tests::commit_fixture_session_boundary(
            self.durable.as_ref(),
            &self.base.session.to_string(),
            answer,
        )
        .await;
        Ok(())
    }

    /// One forced pass over the document as it stands, that finds the
    /// member settled: how often it read the document and its member's
    /// status. A pass that ended early left the read scripted for it
    /// behind, with the document as it was then, so what is scripted is
    /// forgotten first. The document is then scripted for the two reads of
    /// a pass that builds its index again, and what the pass left unread is
    /// forgotten.
    async fn reads_of_a_pass_over_the_document(&self) -> ConsoleLogResult<(usize, usize)> {
        let documents = self.document_reads();
        let statuses = self.status_reads.load(Ordering::SeqCst);
        self.base.service.forget_scripted_history();
        script_backfill_pages(&self.base.service, [Some(self.document.clone())]);
        let pass = self.pass(RefreshGate::Settled).await;
        self.base.service.forget_scripted_history();
        pass?;
        Ok((
            self.document_reads() - documents,
            self.status_reads.load(Ordering::SeqCst) - statuses,
        ))
    }

    /// How often the passes so far read the session's document.
    fn document_reads(&self) -> usize {
        self.base.service.read_calls()
    }

    /// Whether the settled read of the session is kept as owed.
    fn retry_kept(&self) -> ConsoleLogResult<bool> {
        let target = &self.base.target;
        Ok(self
            .base
            .aggregator
            .inner
            .assistant_history_retries
            .lock()
            .map_err(|_| std::io::Error::other("retry lock poisoned"))?
            .contains(&(
                target.entry.registration_id,
                RUNTIME.to_string(),
                target.record.identity.clone(),
                target.session_id.clone(),
            )))
    }

    /// The session's history as the console log holds it: the kind of each
    /// row a pass stored from the document, and its place there.
    async fn stored_history(&self) -> ConsoleLogResult<BTreeSet<(String, Option<String>)>> {
        let session = self.base.session.to_string();
        Ok(self
            .base
            .store
            .inner
            .query_frames(ConsoleTimelineQuery {
                limit: 1_000,
                ..Default::default()
            })
            .await?
            .frames
            .into_iter()
            .filter(|row| {
                row.source.kind == ConsoleFrameSourceKind::SessionHistory
                    && row.session_id.as_deref() == Some(session.as_str())
                    && row.source.source_cursor.is_some()
            })
            .map(|row| (row.kind, row.source.source_cursor))
            .collect())
    }

    /// Pass over the session until a pass stores nothing, four times at
    /// most. The first pass reads the document and stores its history, and a
    /// pass after it takes in the rows that one stored. After a pass that
    /// stored nothing, nothing of the session has moved since its last pass.
    async fn read_until_nothing_is_stored(&self) -> ConsoleLogResult<()> {
        for _ in 0..4 {
            let newest = self.base.store.inner.latest_cursor().await?;
            self.pass(RefreshGate::Settled).await?;
            if self.base.store.inner.latest_cursor().await? == newest {
                break;
            }
        }
        Ok(())
    }

    /// `passes` forced passes of the session as it stands read nothing of
    /// it: not its document and no page of its member's stored frames. Each
    /// asks for its member's status, as before, and finds it settled. They
    /// store nothing.
    async fn passes_read_nothing(&self, passes: usize) -> ConsoleLogResult<()> {
        let documents = self.document_reads();
        let statuses = self.status_reads.load(Ordering::SeqCst);
        let pages = reads_so_far(&self.base.store)?;
        let newest = self.base.store.inner.latest_cursor().await?;
        for _ in 0..passes {
            self.pass(RefreshGate::Settled).await?;
        }
        let stored = self
            .base
            .store
            .inner
            .query_frames(ConsoleTimelineQuery {
                after: newest,
                limit: 1_000,
                ..Default::default()
            })
            .await?
            .frames;
        assert_eq!(
            PassReads {
                documents: self.document_reads() - documents,
                statuses: self.status_reads.load(Ordering::SeqCst) - statuses,
                log_pages: reads_since(&self.base.store, pages)?,
                stored: stored.iter().map(|row| row.kind.clone()).collect(),
            },
            PassReads {
                documents: 0,
                statuses: passes,
                log_pages: Vec::new(),
                stored: Vec::new(),
            },
            "a forced pass of a session nothing moved in reads no session document and no page \
             of its member's stored frames, asks for its member's status once and stores \
             nothing; stored: {:?}",
            stored
                .iter()
                .map(|row| row.dedupe_key.as_str())
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    /// The next forced pass reads the session's document, once, and asks
    /// for its member's status once; the passes after it read nothing of the
    /// session again.
    async fn is_read_once_more(&self, moved: &str) -> ConsoleLogResult<()> {
        let documents = self.document_reads();
        let statuses = self.status_reads.load(Ordering::SeqCst);
        self.pass(RefreshGate::Settled).await?;
        assert_eq!(
            self.document_reads(),
            documents + 1,
            "{moved}: the next forced pass reads the session's document"
        );
        assert_eq!(
            self.status_reads.load(Ordering::SeqCst),
            statuses + 1,
            "{moved}: the pass that reads the document asks for its member's status once"
        );
        self.read_until_nothing_is_stored().await?;
        self.passes_read_nothing(1).await?;
        assert_eq!(
            self.document_reads(),
            documents + 1,
            "{moved}: the document is read once"
        );
        Ok(())
    }
}

/// A read of a member's newest timeline page asks a forced pass of the
/// member's session that owes the settled read, and so does every boundary
/// event of the session. A pass that finds the session as its last complete
/// pass left it, and its member settled, has nothing to publish: the
/// committed boundary is the one that pass read, the console log holds no
/// later notice or answer of the session, and no attempt of it can still
/// settle. Such a pass ends after its small reads and its read of the
/// member's status. Here the session's index is over the bound the cache
/// keeps whole, so what the passes keep of it is the frontier alone.
///
/// RED on the base: every forced pass reads the session's whole document
/// and compares it with the image the last pass verified.
#[tokio::test]
async fn a_forced_pass_of_an_unchanged_session_reads_no_document_and_no_log_page()
-> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    force_frontier_only_cache(&fixture.base.aggregator, &fixture.base.session)?;

    fixture.passes_read_nothing(3).await?;
    assert!(
        !fixture.retry_kept()?,
        "a pass that read nothing keeps no settled read as owed"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The same for a session whose index the cache keeps whole. Such a pass
/// never reuses the image the last pass verified. A pass need not be
/// forced to end this way: it is the settled read it owes that would make
/// it read, so the pass a sweep asks at a registration, which owes that
/// read and is not forced, ends early too.
///
/// RED on the base: every forced pass reads the session's whole document,
/// maps it to frames and builds both snapshots again, to find the ones the
/// log already holds, and so does a pass that owes the settled read and is
/// not forced.
#[tokio::test]
async fn a_forced_pass_of_an_unchanged_session_with_a_whole_index_reads_nothing_either()
-> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;

    fixture.passes_read_nothing(3).await?;
    assert!(
        !fixture.retry_kept()?,
        "a pass that read nothing keeps no settled read as owed"
    );

    let documents = fixture.document_reads();
    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    fixture
        .run_as(
            AssistantHistoryRefreshReason::Recovery,
            false,
            RefreshGate::Settled,
            Some(fixture.document.clone()),
        )
        .await?;
    assert_eq!(
        fixture.document_reads(),
        documents,
        "a pass that owes the settled read and is not forced reads no document either"
    );
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses + 1,
        "it asks for its member's status once"
    );
    assert!(!fixture.retry_kept()?, "and keeps no settled read as owed");
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// What ends it: a boundary append of the session, an answer of the session
/// on the event stream, a commit of the session. The pass after each reads
/// the document once, and the passes after that read nothing again. A row
/// of the member that names nothing of the session's notices or answers (one
/// that parses as no event, a boundary append of another session) is read
/// from the log and ends nothing.
#[tokio::test]
async fn a_session_is_read_again_after_a_commit_or_a_row_of_its_own() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    let session = fixture.base.session.clone();
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&session.to_string());
    fixture.read_until_nothing_is_stored().await?;

    fixture
        .base
        .store
        .append_if_absent(frame(
            "unreadable-append",
            &session,
            "boundary_append_applied",
            json!({ "run_id": "no run" }),
        ))
        .await?;
    fixture
        .base
        .store
        .append_if_absent(applied("another-session", &SessionId::new(), 7, 8))
        .await?;
    let documents = fixture.document_reads();
    let pages = reads_so_far(&fixture.base.store)?;
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents,
        "rows that name nothing of the session leave its document unread"
    );
    let new_rows = reads_since(&fixture.base.store, pages)?;
    assert!(
        new_rows.len() == 1 && new_rows[0].is_some(),
        "the pass reads the new rows of the log, from where its last read ended: {new_rows:?}"
    );
    fixture.passes_read_nothing(1).await?;

    fixture.base.append_attempts(0, 1).await?;
    fixture
        .is_read_once_more("a boundary append of the session")
        .await?;

    fixture
        .base
        .store
        .append_if_absent(block_row("answer", &session, "text_complete", 1))
        .await?;
    fixture
        .is_read_once_more("an answer of the session on the event stream")
        .await?;

    super::tests::commit_fixture_session_boundary(
        fixture.durable.as_ref(),
        &session.to_string(),
        "second",
    )
    .await;
    fixture.is_read_once_more("a commit of the session").await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// An attempt of the session can settle with no commit and no new row, so a
/// session with an attempt that can still read otherwise is read by every
/// forced pass: the pass asks the runtime about the attempt and publishes
/// it once it reads settled. An attempt settled only for now (its input
/// waits in the queue again) is still asked about. Once it reads finalized
/// it is asked about no more, and the session is left unread.
#[tokio::test]
async fn a_forced_pass_asks_about_an_open_attempt_and_publishes_it_when_it_settles()
-> ConsoleLogResult<()> {
    use crate::mob_handle_runtime::notice_attempt_reads;
    let fixture = UnchangedSession::new().await?;
    let session = fixture.base.session.to_string();
    fixture.base.append_attempts(0, 1).await?;
    fixture.read_until_nothing_is_stored().await?;
    assert_eq!(
        fixture.base.newest_snapshot_settled_attempts().await?,
        0,
        "precondition: the attempt is not settled"
    );
    let documents = fixture.document_reads();
    for _ in 0..2 {
        fixture.pass(RefreshGate::Settled).await?;
    }
    assert_eq!(
        fixture.document_reads(),
        documents + 2,
        "a session with an attempt that is not settled is read by every forced pass"
    );

    notice_attempt_reads::answer_requeued(&session);
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.base.newest_snapshot_settled_attempts().await?,
        1,
        "the pass that reads the attempt settled publishes it, though no row and no commit moved"
    );
    fixture.read_until_nothing_is_stored().await?;
    let documents = fixture.document_reads();
    let asked = fixture.base.asked();
    for _ in 0..2 {
        fixture.pass(RefreshGate::Settled).await?;
    }
    assert_eq!(
        fixture.base.asked(),
        asked + 2,
        "an attempt settled only for now is asked about by every forced pass"
    );
    assert_eq!(
        fixture.document_reads(),
        documents + 2,
        "and each of them reads the session"
    );

    notice_attempt_reads::answer_finalized(&session);
    fixture.pass(RefreshGate::Settled).await?;
    let asked = fixture.base.asked();
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    assert_eq!(
        fixture.base.asked(),
        asked,
        "an attempt read finalized is asked about no more"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A pass that found the member unsettled keeps the settled read as owed.
/// The pass that finds the member settled reads the session, though its
/// committed boundary did not move in between.
#[tokio::test]
async fn a_forced_pass_after_an_unsettled_one_reads_at_the_same_boundary() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Pending).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "the unsettled pass reads the session"
    );
    assert!(fixture.retry_kept()?, "and keeps the settled read as owed");

    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 2,
        "the pass that finds the member settled reads, at the boundary the unsettled pass read"
    );
    assert!(!fixture.retry_kept()?, "and owes nothing after it");
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A pass over a session nothing moved in still asks for its member's
/// status, and it goes on as before when the member is not settled: it
/// reads the session and keeps the settled read as owed. The pass that then
/// finds the member settled makes that read, though nothing of the session
/// moved in between. Here the image the earlier passes verified stands
/// through the unsettled pass (the index is kept as a frontier alone), so
/// the read that is kept as owed is all that says a read is due.
#[tokio::test]
async fn a_forced_pass_that_finds_its_member_unsettled_goes_on_as_before() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    force_frontier_only_cache(&fixture.base.aggregator, &fixture.base.session)?;
    fixture.passes_read_nothing(1).await?;

    let documents = fixture.document_reads();
    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    fixture.pass(RefreshGate::Pending).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "a pass that finds its member unsettled reads the session, as before"
    );
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses + 1,
        "its member's status is read once for the pass"
    );
    assert!(fixture.retry_kept()?, "and keeps the settled read as owed");

    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 2,
        "the pass that finds the member settled makes the read that was kept as owed"
    );
    assert!(!fixture.retry_kept()?, "and owes nothing after it");
    fixture.passes_read_nothing(2).await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A forced pass that owes no settled read (the pass an event that is no
/// boundary of the session asks) does not ask for the member's status, and
/// it is not ended early, though nothing of the session moved and its
/// member is settled: it reads the session as before. What it verifies is
/// verified without that status, so the next pass that owes the settled
/// read makes it, once.
#[tokio::test]
async fn a_forced_pass_that_owes_no_settled_read_reads_as_before() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;

    let documents = fixture.document_reads();
    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    fixture
        .run(
            AssistantHistoryRefreshReason::PositiveOnly,
            RefreshGate::Settled,
            Some(fixture.document.clone()),
        )
        .await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "a forced pass that owes no settled read reads the session, as before"
    );
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses,
        "and asks for no status, though its member is settled"
    );
    fixture
        .is_read_once_more("a pass that verified the session without its member's status")
        .await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The frames of the console log can go under the passes: another holder of
/// the log clears it. What the passes verified was verified against frames
/// the log no longer holds, so the next forced pass reads the session's
/// document and stores its history again.
#[tokio::test]
async fn a_forced_pass_restores_the_history_of_a_cleared_log() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    let history = fixture.stored_history().await?;
    assert!(
        !history.is_empty(),
        "precondition: the passes stored the session's history"
    );

    fixture.base.store.clear_frames().await?;
    assert!(fixture.stored_history().await?.is_empty());
    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "a pass over a cleared log reads the session's document"
    );
    assert_eq!(
        fixture.stored_history().await?,
        history,
        "and stores the session's history again"
    );
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// What a registration's passes keep of its sessions goes with the
/// registration: the runtime registered next under the key may stand over
/// another store. Its first pass of the session reads it in full.
#[tokio::test]
async fn a_new_registration_reads_the_session_in_full() -> ConsoleLogResult<()> {
    let mut fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;

    fixture.base.aggregator.unregister_runtime(RUNTIME);
    fixture.base.target = AttemptReadFixture::register(
        &fixture.base.aggregator,
        &fixture.base.runtime,
        &fixture.base.session,
    )?;
    fixture
        .is_read_once_more("a new registration of the runtime")
        .await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A row another writer of the log appends is no row of these passes: here
/// a notice snapshot in a form without the witness of what it was verified
/// against, as an earlier release wrote it. The log's revision moves with
/// the other writer's commit, and this log does not count its member's
/// frames, so nothing says that the frames the passes read all stand: the
/// pass after it trusts nothing it kept. It reads the session in full and
/// publishes the snapshot in the form the passes after it compare with.
#[tokio::test]
async fn a_forced_pass_reads_in_full_after_another_writer_of_the_log() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;

    let mut earlier_form = frame(
        "runtime-notice-snapshot:earlier-form",
        &fixture.base.session,
        "runtime_notice_snapshot",
        json!({ "session_id": fixture.base.session, "complete": true, "notices": [] }),
    );
    earlier_form.source.kind = ConsoleFrameSourceKind::SessionHistory;
    fixture.base.store.append_if_absent(earlier_form).await?;
    fixture
        .base
        .store
        .commit_from_outside_before_reads(1, Duration::ZERO);

    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "the pass after another writer's commit reads the session's document"
    );
    let newest_snapshot = fixture
        .base
        .store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 1_000,
            ..Default::default()
        })
        .await?
        .frames
        .into_iter()
        .rfind(|row| row.kind == "runtime_notice_snapshot")
        .ok_or("no notice snapshot is stored")?;
    assert!(
        newest_snapshot
            .dedupe_key
            .starts_with("runtime-notice-snapshot-v2:"),
        "and publishes the notice snapshot in the current form: {}",
        newest_snapshot.dedupe_key
    );
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// What the passes keep of a session can go while the session stands as it
/// was: the observation of its rows is kept for sixteen sessions, and a
/// discovery sweep drops what was kept of the attempts of a session no
/// member holds. The next forced pass reads the session in full, once (its
/// rows from the first, its attempts from the runtime, its document), and
/// the passes after it read nothing of it again.
#[tokio::test]
async fn an_evicted_session_is_read_in_full_once_then_not_again() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 2;
    let fixture = UnchangedSession::new().await?;
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(
        &fixture.base.session.to_string(),
    );
    fixture.base.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.read_until_nothing_is_stored().await?;
    assert_eq!(fixture.base.asked(), ATTEMPTS);

    for _ in 0..NOTICE_OBSERVATION_CACHE_LIMIT {
        observe(&fixture.base.aggregator, &SessionId::new()).await?;
    }
    assert!(
        !fixture
            .base
            .aggregator
            .inner
            .notice_observations
            .lock()
            .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?
            .entries
            .contains_key(&(
                RUNTIME.to_string(),
                IDENTITY.to_string(),
                fixture.base.session.to_string(),
            )),
        "precondition: the observations of sixteen other sessions pushed this one out"
    );
    let documents = fixture.document_reads();
    let pages = reads_so_far(&fixture.base.store)?;
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        reads_since(&fixture.base.store, pages)?.first(),
        Some(&None),
        "a session whose observation was evicted has its rows read from the first"
    );
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "and its document read"
    );
    assert_eq!(
        fixture.base.asked(),
        ATTEMPTS,
        "what was kept of its attempts still answers for them"
    );
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "the evicted session's document is read once"
    );

    fixture.base.sweep().await?;
    assert_eq!(
        fixture.base.kept(),
        None,
        "precondition: the sweep dropped what was kept of the session's attempts"
    );
    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.base.asked(),
        2 * ATTEMPTS,
        "a session whose attempts are kept no more has each asked about again"
    );
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "and its document read"
    );
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "the document of a session whose attempts were dropped is read once"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A forced pass keeps the settled read as owed before it reads anything,
/// and an identities read asks for the pass of every session with a settled
/// read owed. A pass that ends without reading owes nothing, so the
/// identities read after it asks for no pass.
#[tokio::test]
async fn an_identities_read_after_a_forced_pass_that_read_nothing_asks_for_no_pass()
-> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    let registration = fixture.base.target.entry.registration_id;
    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.document_reads(),
        documents,
        "precondition: the forced pass read nothing of the session"
    );

    let asks = identity_read_asks::count(registration);
    spawn_identity_backfills_for_records(
        fixture.base.aggregator.inner.clone(),
        std::slice::from_ref(&fixture.base.target.record),
    );
    tokio::time::timeout(
        Duration::from_secs(10),
        fixture.base.aggregator.history_backfill_converged(),
    )
    .await
    .map_err(|_| std::io::Error::other("what the identities read asked for did not end"))?;
    assert_eq!(
        identity_read_asks::count(registration),
        asks,
        "the identities read asks for no pass of the session"
    );
    assert!(
        !fixture.retry_kept()?,
        "the pass that read nothing kept no settled read as owed"
    );
    assert_eq!(fixture.document_reads(), documents);
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A pass reads an attempt finalized before it reads the session's
/// document, and keeps that. If the document read then fails, the attempt is
/// published settled nowhere. The next forced pass publishes it: every
/// attempt being kept as finalized does not say that the last published
/// image names them settled.
#[tokio::test]
async fn a_forced_pass_publishes_what_a_failed_pass_read_settled() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.base.append_attempts(0, 1).await?;
    fixture.read_until_nothing_is_stored().await?;
    assert_eq!(
        fixture.base.newest_snapshot_settled_attempts().await?,
        0,
        "precondition: the attempt is not settled"
    );

    // The attempt's input is finalized. The pass that reads it so is one a
    // console event asks (it owes no settled read), and its read of the
    // session's document fails.
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(
        &fixture.base.session.to_string(),
    );
    fixture
        .run(
            AssistantHistoryRefreshReason::PositiveOnly,
            RefreshGate::Settled,
            None,
        )
        .await?;
    assert_eq!(
        fixture.base.kept(),
        Some(1),
        "the pass read the attempt finalized and kept that"
    );
    assert_eq!(
        fixture.base.newest_snapshot_settled_attempts().await?,
        0,
        "and published nothing: it could not read the document"
    );
    assert!(
        !fixture.retry_kept()?,
        "and it keeps no settled read as owed"
    );

    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.base.newest_snapshot_settled_attempts().await?,
        1,
        "the next forced pass publishes the attempt settled"
    );
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(2).await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A pass reads the session's committed boundary at its start and its
/// member's status after that, and a commit of the session can land in
/// between: the member is then settled over a boundary the pass did not
/// read. A pass that found the member settled reads the boundary again, and
/// reads the session when the boundary moved.
///
/// RED before that second read: the pass ends over the boundary it read at
/// its start, and what was committed since is left to the next sweep.
#[tokio::test]
async fn a_commit_that_lands_while_a_pass_asks_for_the_status_makes_it_read() -> ConsoleLogResult<()>
{
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;

    let documents = fixture.document_reads();
    fixture.pass_a_commit_lands_under().await?;
    assert!(
        fixture.document_reads() > documents,
        "a pass under which a commit of the session landed reads the session"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A runtime that no durable runtime store answers for cannot say where a
/// session's committed boundary stands, so nothing says that no commit of
/// the session moved it. A boundary that is not answered now and was not
/// answered at the last pass is no equal boundary: every forced pass of
/// such a session reads it, as before.
#[tokio::test]
async fn a_session_whose_boundary_nothing_answers_is_read_by_every_forced_pass()
-> ConsoleLogResult<()> {
    let fixture = UnchangedSession::with_no_boundary_read().await?;
    fixture.read_until_nothing_is_stored().await?;

    let documents = fixture.document_reads();
    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    for _ in 0..3 {
        fixture.pass(RefreshGate::Settled).await?;
    }
    assert_eq!(
        fixture.document_reads(),
        documents + 3,
        "each forced pass reads the document of a session whose boundary nothing answers"
    );
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses + 3,
        "and asks for its member's status once"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// Frames also go from the log through its own store: the frames of a mob
/// that is destroyed are removed. The log's revision moves with them, so
/// what the passes verified of any session was verified against a log that
/// is no more, and the next forced pass of a session reads it, once.
#[tokio::test]
async fn a_forced_pass_reads_in_full_after_a_mobs_frames_were_removed() -> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    let second = meerkat_mob::MobId::from("second");
    let mut of_the_second = frame(
        "a-frame-of-the-second-mob",
        &fixture.base.session,
        "run_started",
        json!({}),
    );
    of_the_second.mob_id = Some(second.clone());
    fixture.base.store.append_if_absent(of_the_second).await?;
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;

    assert_eq!(
        fixture
            .base
            .store
            .inner
            .remove_frames_of_mob(&second)
            .await?,
        1,
        "precondition: the second mob's frame went"
    );
    fixture
        .is_read_once_more("the frames of another mob removed from the log")
        .await?;
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A status read that does not answer is kept for the member wherever the
/// pass made it, also ahead of its other reads: the member's status is then
/// not read again before its backoff ends. A pass that may not ask cannot
/// find the member settled, so it is not ended early over a session nothing
/// moved in: it reads the session as before and keeps the settled read as
/// owed. Here the image the earlier passes verified stands through the
/// passes that do not find the member settled (the index is kept as a
/// frontier alone).
#[tokio::test]
async fn a_forced_pass_that_may_not_ask_for_its_members_status_reads_as_before()
-> ConsoleLogResult<()> {
    let fixture = UnchangedSession::new().await?;
    fixture.read_until_nothing_is_stored().await?;
    force_frontier_only_cache(&fixture.base.aggregator, &fixture.base.session)?;
    fixture.passes_read_nothing(1).await?;
    let target = &fixture.base.target;
    let member = (
        target.entry.registration_id,
        RUNTIME.to_string(),
        target.record.identity.clone(),
        target.session_id.clone(),
    );
    let unanswered_reads = || -> ConsoleLogResult<Option<u32>> {
        Ok(fixture
            .base
            .aggregator
            .inner
            .status_unknown_backoff
            .lock()
            .map_err(|_| std::io::Error::other("status backoff lock poisoned"))?
            .get(&member)
            .map(|backoff| backoff.unknown_reads))
    };
    assert_eq!(
        unanswered_reads()?,
        None,
        "precondition: no backoff runs for the member"
    );

    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    fixture.pass(RefreshGate::StatusUnknown).await?;
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses + 1,
        "the pass asks for its member's status once"
    );
    assert_eq!(
        unanswered_reads()?,
        Some(1),
        "a status read that did not answer starts the member's backoff"
    );
    assert!(
        fixture.retry_kept()?,
        "and the pass keeps the settled read as owed"
    );

    // The backoff is held open, so that the next pass falls inside it
    // however long this row is kept from running.
    fixture
        .base
        .aggregator
        .inner
        .status_unknown_backoff
        .lock()
        .map_err(|_| std::io::Error::other("status backoff lock poisoned"))?
        .insert(
            member.clone(),
            StatusUnknownBackoff {
                unknown_reads: 1,
                not_before: tokio::time::Instant::now() + Duration::from_mins(10),
            },
        );
    let documents = fixture.document_reads();
    let statuses = fixture.status_reads.load(Ordering::SeqCst);
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses,
        "a pass inside the backoff asks for no status"
    );
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "and reads the session, as before"
    );
    assert!(fixture.retry_kept()?, "and keeps the settled read as owed");

    // No pass leaves a backoff running with no settled read owed: the pass
    // whose status read did not answer keeps one. It is taken out by hand
    // here, so that the backoff alone keeps the next pass from asking.
    fixture
        .base
        .aggregator
        .inner
        .assistant_history_retries
        .lock()
        .map_err(|_| std::io::Error::other("retry lock poisoned"))?
        .remove(&member);
    let documents = fixture.document_reads();
    fixture.pass(RefreshGate::Settled).await?;
    assert_eq!(
        fixture.status_reads.load(Ordering::SeqCst),
        statuses,
        "nor does a pass inside the backoff that owed nothing from before"
    );
    assert_eq!(
        fixture.document_reads(),
        documents + 1,
        "and it reads the session too"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The same commit under a pass of the session's own slot, as events ask
/// for passes: the pass is held at the console's own status read, the
/// session is committed with another document of as many messages (its
/// answer replaced), and a boundary event asks for the session's next pass
/// meanwhile, which the slot owes. Let go, the status answers settled. What
/// the commit brought is stored, the pass the slot owed ran, the boundary
/// kept for the session is the one its store answers now, and the passes
/// after that read nothing of the session.
#[tokio::test]
async fn a_commit_under_a_held_pass_of_the_slot_is_stored_and_the_owed_pass_runs()
-> ConsoleLogResult<()> {
    use assistant_history_refresh::core_status_reads;
    const REPLACED: &str = "The answer that replaced it.";
    let fixture = UnchangedSession::new().await?;
    let session = fixture.base.session.to_string();
    fixture.read_until_nothing_is_stored().await?;
    fixture.passes_read_nothing(1).await?;
    let inner = fixture.base.aggregator.inner.clone();

    let hold = core_status_reads::answer_settled_when_let_go(&session);
    let observed = core_status_reads::count(&session);
    let held = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        fixture.base.target.clone(),
        true,
    ));
    tokio::time::timeout(Duration::from_secs(30), hold.arrived())
        .await
        .map_err(|_| std::io::Error::other("the held pass did not ask for its member's status"))?;

    // The session is committed while the pass waits for the status: the
    // document it holds now has as many messages, and another answer.
    let mut replaced = fixture.document.messages.clone();
    replaced[1] = serde_json::from_value(json!({
        "role": "block_assistant",
        "blocks": [{
            "block_type": "text",
            "data": { "text": REPLACED },
        }],
        "assistant_message_id": "0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c4f",
        "stop_reason": "end_turn",
        "created_at": "1970-01-01T00:00:00.100Z",
    }))?;
    let replaced = backfill_test_page(&fixture.base.session, &replaced);
    super::tests::commit_fixture_session_boundary(fixture.durable.as_ref(), &session, "replaced")
        .await;
    // The passes before left pages of the earlier document unread.
    fixture.base.service.forget_scripted_history();
    script_backfill_pages(
        &fixture.base.service,
        std::iter::repeat_n(Some(replaced), 8),
    );
    let mut boundary = fixture.base.target.clone();
    boundary.assistant_refresh = AssistantHistoryRefreshReason::SessionBoundary {
        session_id: session.clone(),
    };
    run_targeted_session_history_backfill(inner.clone(), boundary, true).await?;

    hold.let_go(64);
    targeted_pass_ended(held).await?;
    tokio::time::timeout(
        Duration::from_secs(30),
        fixture.base.aggregator.history_backfill_converged(),
    )
    .await
    .map_err(|_| std::io::Error::other("the passes that were asked for did not all end"))?;

    assert!(
        core_status_reads::count(&session) >= observed + 2,
        "the pass that was held and the pass the slot owed each asked for the status"
    );
    let stored = fixture
        .base
        .store
        .inner
        .query_frames(ConsoleTimelineQuery {
            limit: 1_000,
            ..Default::default()
        })
        .await?
        .frames;
    assert!(
        stored.iter().any(|row| {
            row.source.kind == ConsoleFrameSourceKind::SessionHistory
                && row.session_id.as_deref() == Some(session.as_str())
                && row.payload.to_string().contains(REPLACED)
        }),
        "what the commit brought is stored"
    );
    let answered_now = fixture
        .base
        .target
        .entry
        .runtime
        .session_boundary_authority(&session)
        .await;
    let kept = inner
        .session_backfill_authorities
        .lock()
        .map_err(|_| std::io::Error::other("authority lock poisoned"))?
        .get(&session_history_watermark_runtime_key(RUNTIME, &session))
        .cloned();
    assert!(
        kept.is_some() && kept == answered_now,
        "the boundary kept for the session is the one its store answers now"
    );

    let documents = fixture.document_reads();
    for _ in 0..3 {
        run_targeted_session_history_backfill(inner.clone(), fixture.base.target.clone(), true)
            .await?;
    }
    assert_eq!(
        fixture.document_reads(),
        documents,
        "the passes after that read nothing of the session"
    );
    assert!(
        !fixture.retry_kept()?,
        "and no settled read is kept as owed"
    );
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the session's slot is free again"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A client that shows a member's timeline asks for its newest page again
/// and again, and each request asks a forced pass of the member's session
/// once the newest history frame the log holds of the member is two seconds
/// old. Through the console's own route, slot and status read: once the
/// session's history is published, the requests that follow make no pass
/// read the session's document, however many they are, leave no settled
/// read owed, and are answered the same page.
#[tokio::test]
async fn requests_for_a_members_newest_page_read_no_history_once_it_is_published()
-> ConsoleLogResult<()> {
    use assistant_history_refresh::core_status_reads;
    const REQUESTS: usize = 5;
    let durable: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let (_temp, runtime, service) = super::tests::build_stress_runtime_with_durable_runtime_store(
        1,
        Duration::ZERO,
        Some(durable.clone()),
    )
    .await;
    let aggregator = MetaConsoleAggregator::in_memory();
    let mut entry = super::tests::runtime_entry_for_test(RUNTIME, &runtime);
    entry.identity_namespace.clear();
    aggregator
        .inner
        .runtimes
        .write()
        .map_err(|_| std::io::Error::other("runtime registration lock poisoned"))?
        .insert(RUNTIME.into(), entry);
    let mut target = AttemptReadFixture::seated_target(&aggregator).await?;
    target.assistant_refresh = AssistantHistoryRefreshReason::Recovery;
    let session = SessionId::parse(&target.session_id)
        .map_err(|_| std::io::Error::other("the seated member's session id does not parse"))?;
    super::tests::commit_fixture_session_boundary(
        durable.as_ref(),
        &target.session_id,
        "committed",
    )
    .await;
    if target
        .entry
        .runtime
        .session_boundary_authority(&target.session_id)
        .await
        .is_none()
    {
        return Err("the session's committed boundary cannot be read".into());
    }
    // The console's own status read answers settled: a unit fixture has no
    // runtime-backed session service to say that no commit is pending.
    core_status_reads::answer_settled(&target.session_id);
    // Built once: a message made again carries another creation time, and
    // is another document.
    let answer: Message = serde_json::from_value(json!({
        "role": "block_assistant",
        "blocks": [{
            "block_type": "text",
            "data": { "text": "An answer the session holds." },
        }],
        "assistant_message_id": "0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c4e",
        "stop_reason": "end_turn",
        "created_at": "1970-01-01T00:00:00.100Z",
    }))?;
    let document = backfill_test_page(
        &session,
        &[
            Message::User(meerkat_core::types::UserMessage::compaction_summary(
                "Context from runtime.",
            )),
            answer,
            Message::SystemNotice(notice(&session, 10, 20)),
        ],
    );
    let inner = aggregator.inner.clone();
    // The passes that publish the session's history, until one stores
    // nothing.
    for _ in 0..4 {
        let newest = aggregator.store().latest_cursor().await?;
        script_backfill_pages(&service, [Some(document.clone())]);
        backfill_one_session_history(inner.clone(), target.clone(), true).await?;
        if aggregator.store().latest_cursor().await? == newest {
            break;
        }
    }
    // A request asks for a pass once the member's newest history frame is
    // this old.
    tokio::time::sleep(Duration::from_millis(
        SESSION_HISTORY_GROWING_REFRESH_TTL_MS + 250,
    ))
    .await;

    let reads = service.read_calls();
    // The passes asked for the member once it was found: each request
    // records the member it asks for, and then the session it found.
    let found = || {
        aggregator
            .history_passes_asked()
            .iter()
            .filter(|asked| {
                matches!(
                    asked,
                    HistoryPassAsked::OfFoundMember { session_id, .. }
                        if *session_id == target.session_id
                )
            })
            .count()
    };
    let asked = found();
    let observed = core_status_reads::count(&target.session_id);
    let mut answers = Vec::new();
    for _ in 0..REQUESTS {
        let page = aggregator
            .query_timeline_windowed(ConsoleTimelineWindowQuery {
                identity: Some(target.record.identity.clone()),
                mode: ConsoleTimelineMode::Recent,
                limit: 200,
                ..Default::default()
            })
            .await?;
        tokio::time::timeout(
            Duration::from_secs(30),
            aggregator.history_backfill_converged(),
        )
        .await
        .map_err(|_| std::io::Error::other("the pass a request asked for did not end"))?;
        answers.push((
            page.frames
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            page.latest_cursor,
            page.next_cursor,
        ));
    }
    let owed = inner
        .assistant_history_retries
        .lock()
        .map_err(|_| std::io::Error::other("retry lock poisoned"))?
        .len();
    assert_eq!(
        (
            found() - asked,
            core_status_reads::count(&target.session_id) - observed,
            service.read_calls() - reads,
            owed,
        ),
        (REQUESTS, REQUESTS, 0, 0),
        "each request asks for a pass of the member's session, and each of those passes \
         runs and asks for its member's status once (the first two); none reads the \
         session's document, and no settled read is kept as owed (the last two)"
    );
    assert!(
        answers.windows(2).all(|pair| pair[0] == pair[1]),
        "every request is answered the same page"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// What the history indexes of the cached sessions may weigh together: what
/// sixteen sessions could hold when each was cut at 8 MiB.
const INDEX_BUDGET: usize = 128 * 1024 * 1024;
/// The weight above which one session's index was cut down to its frontier,
/// whatever the other sessions held.
const EARLIER_CUT: usize = 8 * 1024 * 1024;

fn observation_key(session: &SessionId) -> (String, String, String) {
    (
        RUNTIME.to_string(),
        IDENTITY.to_string(),
        session.to_string(),
    )
}

/// Keep the cached observation of `session` again with an index that weighs
/// `bytes`, through the cache's own rule. A row weighs an index this way
/// without the many thousands of stored frames that would make it so heavy.
fn weigh_cached_index(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
    bytes: usize,
) -> ConsoleLogResult<()> {
    let key = observation_key(session);
    let mut observed = aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?
        .entries
        .get(&key)
        .ok_or("the session has no cached observation")?
        .clone();
    observed.retained_bytes = bytes;
    cache_notice_observation(&aggregator.inner, key, &observed);
    Ok(())
}

/// Whether the cache holds the history index of `session` whole.
fn cached_index_is_whole(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
) -> ConsoleLogResult<bool> {
    let cache = aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?;
    let cached = cache
        .entries
        .get(&observation_key(session))
        .ok_or("the session has no cached observation")?;
    Ok(cached.history_index_complete && !cached.canonical_frames.is_empty())
}

/// What the cached history indexes weigh together.
fn cached_index_bytes(aggregator: &MetaConsoleAggregator) -> ConsoleLogResult<usize> {
    Ok(aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?
        .entries
        .values()
        .map(|cached| cached.retained_bytes)
        .sum())
}

/// A session of the fixture's member with one stored history frame, and its
/// observation in the cache: an index a row can weigh.
async fn observed_session(aggregator: &MetaConsoleAggregator) -> ConsoleLogResult<SessionId> {
    let session = SessionId::new();
    append_canonical_message(
        aggregator,
        &session,
        1,
        &assistant_message("An answer the session holds.")?,
    )
    .await?;
    observe(aggregator, &session).await?;
    Ok(session)
}

/// The history indexes of the sessions the cache holds share one budget of
/// 128 MiB: what sixteen sessions could hold when each was cut at 8 MiB. A
/// session whose index weighs more than that cut keeps it while the others
/// leave room, so the pass after an append of the session finds the index
/// it left and reads the session's document once.
///
/// RED on the base: an index above 8 MiB is cut down to its frontier
/// whatever the other sessions hold. The pass after an append then reads
/// the member's stored frames from the first to build the index again, and
/// reads the document and its member's status a second time.
#[tokio::test]
async fn a_session_above_the_earlier_cut_keeps_its_index_and_an_append_rebuilds_nothing()
-> ConsoleLogResult<()> {
    let mut fixture = UnchangedSession::new().await?;
    let session = fixture.base.session.clone();
    fixture.read_until_nothing_is_stored().await?;
    weigh_cached_index(&fixture.base.aggregator, &session, EARLIER_CUT + 1)?;
    let kept = cached_index_is_whole(&fixture.base.aggregator, &session)?;

    let stored = fixture.stored_history().await?;
    fixture
        .append_an_answer("0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c50")
        .await?;
    assert_eq!(
        (kept, fixture.reads_of_a_pass_over_the_document().await?),
        (true, (1, 1)),
        "an index above the earlier cut is kept whole while the budget has room for it, and \
         the pass after an append reads the session's document and its member's status once: \
         it builds no index again"
    );
    assert!(
        fixture.stored_history().await?.len() > stored.len(),
        "and stores the appended answer"
    );
    assert!(
        cached_index_is_whole(&fixture.base.aggregator, &session)?,
        "the index is kept whole after the pass"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// When the cached indexes weigh more than the budget together, the
/// heaviest gives its index up and keeps its frontier; the others keep
/// theirs.
///
/// RED on the base: each of the three is above 8 MiB, so each is cut down
/// to its frontier by itself.
#[tokio::test]
async fn over_the_budget_the_heaviest_index_goes_first() -> ConsoleLogResult<()> {
    const MIB: usize = 1024 * 1024;
    let aggregator = MetaConsoleAggregator::in_memory();
    let heaviest = observed_session(&aggregator).await?;
    let middle = observed_session(&aggregator).await?;
    let lightest = observed_session(&aggregator).await?;
    let whole = |aggregator: &MetaConsoleAggregator| -> ConsoleLogResult<[bool; 3]> {
        Ok([
            cached_index_is_whole(aggregator, &heaviest)?,
            cached_index_is_whole(aggregator, &middle)?,
            cached_index_is_whole(aggregator, &lightest)?,
        ])
    };

    weigh_cached_index(&aggregator, &heaviest, 60 * MIB)?;
    weigh_cached_index(&aggregator, &middle, 50 * MIB)?;
    assert_eq!(
        (whole(&aggregator)?, cached_index_bytes(&aggregator)?),
        (
            [true, true, true],
            110 * MIB + lightest_weight(&aggregator, &lightest)?
        ),
        "two indexes of 110 MiB together are within the budget: every index is kept"
    );

    weigh_cached_index(&aggregator, &lightest, 30 * MIB)?;
    assert_eq!(
        (whole(&aggregator)?, cached_index_bytes(&aggregator)?),
        ([false, true, true], 80 * MIB),
        "140 MiB are over the budget: the heaviest index goes, and the write that went over \
         the budget keeps its own"
    );

    // Its frontier is kept: its place in the log stands, and its index is
    // not whole.
    let observed = observe(&aggregator, &heaviest).await?;
    assert!(
        !observed.history_index_complete && observed.observed_through > 0,
        "the session that lost its index keeps its place in the log"
    );
    Ok(())
}

/// The weight of the one index of the row above that no write weighed yet.
fn lightest_weight(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
) -> ConsoleLogResult<usize> {
    Ok(aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?
        .entries
        .get(&observation_key(session))
        .ok_or("the session has no cached observation")?
        .retained_bytes)
}

/// The cached indexes never weigh more than the budget together, and no
/// index goes while the budget has room: of sixteen sessions at 9 MiB each
/// (144 MiB), fourteen keep their index (126 MiB) and two give theirs up.
///
/// RED on the base: every index above 8 MiB is cut by itself, so none of
/// the sixteen is kept.
#[tokio::test]
async fn the_cached_indexes_never_weigh_more_than_the_budget() -> ConsoleLogResult<()> {
    const MIB: usize = 1024 * 1024;
    let aggregator = MetaConsoleAggregator::in_memory();
    let mut sessions = Vec::new();
    for _ in 0..NOTICE_OBSERVATION_CACHE_LIMIT {
        sessions.push(observed_session(&aggregator).await?);
    }
    for (weighed, session) in sessions.iter().enumerate() {
        weigh_cached_index(&aggregator, session, 9 * MIB)?;
        let total = cached_index_bytes(&aggregator)?;
        assert!(
            total <= INDEX_BUDGET,
            "after {} indexes of 9 MiB the cache holds {total} bytes of them",
            weighed + 1
        );
    }
    let mut kept = 0;
    for session in &sessions {
        if cached_index_is_whole(&aggregator, session)? {
            kept += 1;
        }
    }
    // The unweighed indexes of the first writes are a few hundred bytes
    // each, so the fifteenth write is the first over the budget.
    assert_eq!(
        (kept, cached_index_bytes(&aggregator)?),
        (14, 14 * 9 * MIB),
        "fourteen indexes of 9 MiB fit the budget of 128 MiB, and no more go than must"
    );
    Ok(())
}

/// What the cache counts for the cached observation of `session`: its index
/// and what it keeps beside it.
fn cached_weight(
    aggregator: &MetaConsoleAggregator,
    session: &SessionId,
) -> ConsoleLogResult<usize> {
    let cache = aggregator
        .inner
        .notice_observations
        .lock()
        .map_err(|_| std::io::Error::other("notice observation cache lock poisoned"))?;
    let cached = cache
        .entries
        .get(&observation_key(session))
        .ok_or("the session has no cached observation")?;
    Ok(notice_observation_weight(cached))
}

/// The largest index goes first. While sixteen entries weigh more than the
/// budget together, the largest of their indexes is above the earlier cut,
/// less the few hundred bytes an entry keeps beside its index. So, to
/// within those bytes, an index that goes is one the cut dropped too, and
/// an index under the cut stays whatever the others weigh. The oldest, the
/// newest or the lightest going first would take one the cut kept.
///
/// Fifteen entries weigh under the cut as the cache counts them, and one
/// holds an index of 9 MiB; it is neither the first nor the last written.
/// Together they are over the budget: that one index goes, and none of the
/// fifteen.
///
/// Not red on the base, where the cut kept the fifteen and dropped the one:
/// the row holds which index goes.
#[tokio::test]
async fn the_budget_takes_no_index_the_earlier_cut_kept() -> ConsoleLogResult<()> {
    const MIB: usize = 1024 * 1024;
    // More than an entry keeps beside its index.
    const BESIDE: usize = 4096;
    const ABOVE_THE_CUT: usize = 7;
    let aggregator = MetaConsoleAggregator::in_memory();
    let mut sessions = Vec::new();
    for _ in 0..NOTICE_OBSERVATION_CACHE_LIMIT {
        sessions.push(observed_session(&aggregator).await?);
    }
    for (written, session) in sessions.iter().enumerate() {
        if written == ABOVE_THE_CUT {
            weigh_cached_index(&aggregator, session, 9 * MIB)?;
        } else {
            weigh_cached_index(&aggregator, session, EARLIER_CUT - BESIDE)?;
            assert!(
                cached_weight(&aggregator, session)? <= EARLIER_CUT,
                "precondition: the earlier cut kept the index written as number {written}"
            );
        }
    }
    let mut gone = Vec::new();
    for (written, session) in sessions.iter().enumerate() {
        if !cached_index_is_whole(&aggregator, session)? {
            gone.push(written);
        }
    }
    assert_eq!(
        gone,
        [ABOVE_THE_CUT],
        "the sixteen weigh more than the budget together: the one index above the earlier \
         cut goes, and none of the fifteen under it"
    );
    Ok(())
}

/// A session whose index left the cache has it built again by the next pass
/// that finds its document changed, from the member's stored frames: once,
/// and the gateway's log says so in one line at the debug level. The pass
/// leaves the index it built in the cache, so the pass after the next
/// append builds nothing.
///
/// RED on the base: the pass builds the index again and says nothing.
#[tokio::test]
async fn a_session_that_lost_its_index_builds_it_again_once_and_the_log_says_so()
-> ConsoleLogResult<()> {
    const REBUILD: &str = "history index left the cache";
    let mut fixture = UnchangedSession::new().await?;
    let session = fixture.base.session.clone();
    fixture.read_until_nothing_is_stored().await?;
    weigh_cached_index(&fixture.base.aggregator, &session, INDEX_BUDGET + 1)?;
    assert!(
        !cached_index_is_whole(&fixture.base.aggregator, &session)?,
        "precondition: an index heavier than the whole budget is not kept"
    );

    fixture
        .append_an_answer("0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c51")
        .await?;
    let (reads, log) = crate::test_diagnostics::capture_at(
        tracing::Level::DEBUG,
        fixture.reads_of_a_pass_over_the_document(),
    )
    .await;
    let lines: Vec<&str> = log.lines().filter(|line| line.contains(REBUILD)).collect();
    assert_eq!(
        (reads?, lines.len()),
        ((2, 2), 1),
        "the pass that finds the index gone reads the document, builds the index again, and \
         reads the document and its member's status a second time; the log says so once: \
         {lines:?}"
    );
    assert!(
        lines
            .iter()
            .all(|line| line.contains("DEBUG") && line.contains(&session.to_string())),
        "the line is at the debug level and names the session: {lines:?}"
    );
    assert!(
        cached_index_is_whole(&fixture.base.aggregator, &session)?,
        "the pass leaves the index it built in the cache"
    );

    fixture
        .append_an_answer("0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c52")
        .await?;
    let (reads, log) = crate::test_diagnostics::capture_at(
        tracing::Level::DEBUG,
        fixture.reads_of_a_pass_over_the_document(),
    )
    .await;
    assert_eq!(
        (
            reads?,
            log.lines().filter(|line| line.contains(REBUILD)).count()
        ),
        ((1, 1), 0),
        "the pass after the next append builds nothing again, and the log says nothing of it"
    );
    fixture.base.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A console log in a SQLite file as a console's aggregator holds it, and a
/// second connection to the same file, as another holder of the file has
/// one. The rows live in the file, and what the second connection commits
/// it commits for real: the first connection sees the file's data version
/// move. Recorded here: the cursor each page read through the first starts
/// after, and how often the first is asked for a member's count.
struct SharedSqliteLog {
    path: std::path::PathBuf,
    held: SqliteConsoleLogStore,
    other: SqliteConsoleLogStore,
    pages: std::sync::Mutex<Vec<Option<u64>>>,
    // How many more reads of the log's revision each find a commit of the
    // second connection since the read before, and how many it made.
    commits_before_revision_reads: AtomicUsize,
    commits: AtomicUsize,
    // How often the first connection was asked how many frames of a member
    // it holds up to a cursor.
    counts: AtomicUsize,
}

/// A member other than the one the rows' passes read.
const ANOTHER_MEMBER: &str = "another-worker";

impl SharedSqliteLog {
    fn open(path: std::path::PathBuf) -> ConsoleLogResult<Arc<Self>> {
        Ok(Arc::new(Self {
            held: SqliteConsoleLogStore::open(&path)?,
            other: SqliteConsoleLogStore::open(&path)?,
            path,
            pages: std::sync::Mutex::new(Vec::new()),
            commits_before_revision_reads: AtomicUsize::new(0),
            commits: AtomicUsize::new(0),
            counts: AtomicUsize::new(0),
        }))
    }

    /// The pages read through the first connection since the last call,
    /// each by the cursor it started after.
    fn pages_read(&self) -> ConsoleLogResult<Vec<Option<u64>>> {
        Ok(std::mem::take(&mut *self.pages.lock().map_err(|_| {
            std::io::Error::other("page log lock poisoned")
        })?))
    }

    /// The second connection stores one frame of another member.
    async fn commit_of_the_other_connection(&self, session: &SessionId) -> ConsoleLogResult<()> {
        let commit = self.commits.fetch_add(1, Ordering::SeqCst);
        let mut row = frame(
            &format!("another-member-{commit}"),
            session,
            "run_started",
            json!({}),
        );
        row.identity = ANOTHER_MEMBER.to_string();
        row.conversation_id = Some(ANOTHER_MEMBER.to_string());
        let before = self.held.history_prefix_revision().await?;
        self.other.append_if_absent(row).await?;
        assert_ne!(
            self.held.history_prefix_revision().await?,
            before,
            "precondition: the second connection's commit moves the first one's revision"
        );
        Ok(())
    }
}

#[async_trait::async_trait]
impl ConsoleLogStore for SharedSqliteLog {
    async fn append_if_absent(&self, row: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.held.append_if_absent(row).await
    }

    async fn update_frame_status(
        &self,
        id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.held.update_frame_status(id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        self.pages
            .lock()
            .map_err(|_| std::io::Error::other("page log lock poisoned"))?
            .push(query.after.as_ref().and_then(ConsoleCursor::seq));
        self.held.query_frames(query).await
    }

    async fn query_windowed_frames(
        &self,
        query: ConsoleTimelineWindowQuery,
    ) -> ConsoleLogResult<ConsoleTimelineWindowPage> {
        self.held.query_windowed_frames(query).await
    }

    async fn frame_by_dedupe_key(&self, key: &str) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.held.frame_by_dedupe_key(key).await
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        self.held.latest_cursor().await
    }

    async fn history_prefix_revision(&self) -> ConsoleLogResult<Option<String>> {
        let commit_first = self
            .commits_before_revision_reads
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if commit_first {
            let commit = self.commits.fetch_add(1, Ordering::SeqCst);
            let mut row = frame(
                &format!("another-member-{commit}"),
                &SessionId::new(),
                "run_started",
                json!({}),
            );
            row.identity = ANOTHER_MEMBER.to_string();
            row.conversation_id = Some(ANOTHER_MEMBER.to_string());
            self.other.append_if_absent(row).await?;
        }
        self.held.history_prefix_revision().await
    }

    async fn member_frames_through(
        &self,
        since: &str,
        mob_id: Option<&meerkat_mob::MobId>,
        identity: &str,
        through: &ConsoleCursor,
        with_streamed_deltas: bool,
    ) -> ConsoleLogResult<Option<u64>> {
        self.counts.fetch_add(1, Ordering::SeqCst);
        self.held
            .member_frames_through(since, mob_id, identity, through, with_streamed_deltas)
            .await
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        self.held.clear_frames().await
    }

    async fn record_source_watermark(
        &self,
        runtime: &str,
        kind: ConsoleFrameSourceKind,
        cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.held
            .record_source_watermark(runtime, kind, cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime: &str,
        kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        self.held.source_watermark(runtime, kind).await
    }
}

/// What an observation holds of a session's frames, as two observations of
/// one log must agree on it.
fn observed_content(
    observation: &RuntimeNoticeObservation,
) -> (BTreeSet<(String, String)>, u64, u64, u64, bool) {
    (
        observation.attempt_strings(),
        observation.observed_through,
        observation.relevant_frontier,
        observation.assistant_frontier,
        observation.has_notice_history,
    )
}

/// A pass keeps its place in its member's frames, and what it folded of
/// them, across a commit of another connection to the console log: the
/// commit says nothing about the frames below that place, and the log can
/// say by the member's index alone whether they all still stand. The pass
/// then reads only the frames behind its place.
///
/// RED on the base: any commit of another connection drops the place, and
/// the pass reads every frame the member ever stored again.
#[tokio::test]
async fn a_pass_keeps_its_place_after_a_commit_of_another_connection() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    let first = observe(&aggregator, &session).await?;
    assert_eq!(
        log.pages_read()?,
        vec![None],
        "the first observation reads the member's frames from the first"
    );

    log.commit_of_the_other_connection(&session).await?;
    let newest = log
        .append_if_absent(applied("applied-after", &session, 10, 200))
        .await?
        .frame;
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        log.pages_read()?,
        vec![Some(first.observed_through)],
        "after a commit of another connection the observation reads only behind its place"
    );
    assert_eq!(observed.attempts.len(), 6);
    assert_eq!(
        observed.relevant_frontier,
        newest.cursor.seq().ok_or("missing assigned cursor")?
    );
    let read_whole = observe(
        &MetaConsoleAggregator::new(Arc::new(SqliteConsoleLogStore::open(&log.path)?)),
        &session,
    )
    .await?;
    assert_eq!(
        observed_content(&observed),
        observed_content(&read_whole),
        "the kept observation holds what one that reads every frame holds"
    );

    // A commit that stores nothing of the member: nothing is behind the
    // place, and the place stands.
    log.commit_of_the_other_connection(&session).await?;
    observe(&aggregator, &session).await?;
    let pages = log.pages_read()?;
    assert!(
        pages.iter().all(Option::is_some),
        "a second commit of another connection drops the place no more than the first: {pages:?}"
    );
    Ok(())
}

/// A frame of the member that goes from below a pass's place (another
/// connection removes it, as a retention of the log would) takes the place
/// with it: the pass reads the member's frames from the first, and holds
/// nothing of the frame that went.
#[tokio::test]
async fn a_frame_removed_below_a_passs_place_makes_it_read_from_the_first() -> ConsoleLogResult<()>
{
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    let first = observe(&aggregator, &session).await?;
    assert_eq!(first.attempts.len(), 5);
    log.pages_read()?;

    let removed = rusqlite::Connection::open(&log.path)?.execute(
        "DELETE FROM console_frames WHERE dedupe_key = ?1",
        ["applied-2"],
    )?;
    assert_eq!(removed, 1, "precondition: one frame of the member went");
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        log.pages_read()?.first(),
        Some(&None),
        "a frame gone from below the place: the member's frames are read from the first"
    );
    assert_eq!(
        observed.attempts,
        [100, 101, 103, 104]
            .into_iter()
            .map(|input| attempt(10, input))
            .collect::<BTreeSet<_>>(),
        "and the observation holds nothing of the frame that went"
    );
    Ok(())
}

/// The console's own compaction removes a streamed block's delta rows from
/// below a pass's place once the block's complete row is stored, and moves
/// no revision. The frames that are no delta rows all stand, so a commit of
/// another connection after it still leaves the pass its place.
///
/// RED on the base: the commit of the other connection drops the place.
#[tokio::test]
async fn a_block_compacted_below_a_passs_place_leaves_the_place() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    log.append_if_absent(frame("run-start", &session, "run_started", json!({})))
        .await?;
    let first_delta = log
        .append_if_absent(block_row("delta-0", &session, "text_delta", 1))
        .await?
        .frame;
    for sequence in 2..=3 {
        log.append_if_absent(block_row(
            &format!("delta-{}", sequence - 1),
            &session,
            "text_delta",
            sequence,
        ))
        .await?;
    }
    let first = observe(&aggregator, &session).await?;
    log.pages_read()?;

    let complete = log
        .append_if_absent(block_row("complete", &session, "text_complete", 4))
        .await?
        .frame;
    let removed = log
        .held
        .compact_message_deltas(&ConsoleDeltaCompaction::new(
            RUNTIME,
            IDENTITY,
            ConsoleDeltaKind::Text,
            BLOCK_MESSAGE,
            first_delta.cursor,
            complete.cursor.clone(),
        ))
        .await?;
    assert_eq!(
        removed, 2,
        "precondition: two delta rows went from below the place"
    );
    log.commit_of_the_other_connection(&session).await?;
    let observed = observe(&aggregator, &session).await?;
    // Behind the place lie the complete row and, after it, nothing of the
    // member: the pass may ask for a page after each.
    let pages = log.pages_read()?;
    assert!(
        !pages.is_empty()
            && pages
                .iter()
                .all(|after| after.is_some_and(|after| after >= first.observed_through)),
        "delta rows the console's own compaction removed do not cost the pass its place: \
         {pages:?}"
    );
    assert_eq!(
        observed.assistant_frontier,
        complete.cursor.seq().ok_or("missing assigned cursor")?,
        "and the frames behind the place are read"
    );
    Ok(())
}

/// A log whose frames were cleared through the console's own store gives
/// its cursors out again, so no count says what stands below a place: the
/// pass reads the member's frames from the first, however many the log holds
/// below the place by then.
#[tokio::test]
async fn a_log_cleared_through_its_own_store_is_read_from_the_first() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    observe(&aggregator, &session).await?;
    log.pages_read()?;

    // As many frames of the member as before, under the same keys, of
    // another run: the count below the place and the anchor row are as
    // they were, and every frame is another.
    log.clear_frames().await?;
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            11,
            100 + index,
        ))
        .await?;
    }
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        log.pages_read()?.first(),
        Some(&None),
        "a cleared log is read from the first"
    );
    assert_eq!(
        observed.attempts,
        (100..105)
            .map(|input| attempt(11, input))
            .collect::<BTreeSet<_>>(),
        "and the observation holds the frames stored since"
    );
    Ok(())
}

/// What a pass folded is kept for its process: a console started again
/// reads the member's frames from the first, once, and keeps its place
/// after that as any other.
#[tokio::test]
async fn a_console_started_again_reads_from_the_first_once() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    observe(&MetaConsoleAggregator::new(log.clone()), &session).await?;
    log.pages_read()?;

    let started_again = MetaConsoleAggregator::new(log.clone());
    observe(&started_again, &session).await?;
    assert_eq!(
        log.pages_read()?,
        vec![None],
        "the first observation after a start reads from the first"
    );
    log.commit_of_the_other_connection(&session).await?;
    observe(&started_again, &session).await?;
    let pages = log.pages_read()?;
    assert!(
        !pages.is_empty() && pages.iter().all(Option::is_some),
        "the one after it reads behind its place: {pages:?}"
    );
    Ok(())
}

/// A log that does not count its member's frames loses nothing: a pass
/// over it reads behind its place while the revision stands, and drops the
/// place and reads the member's frames from the first when the revision
/// moved, as every pass did before. The store here keeps what the trait
/// provides for the count.
#[tokio::test]
async fn a_log_that_counts_no_frames_is_read_from_the_first_at_a_moved_revision()
-> ConsoleLogResult<()> {
    let store = Arc::new(ObservedStore::new(Vec::new(), None));
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let session = SessionId::new();
    for index in 0..5 {
        store
            .append_if_absent(applied(
                &format!("applied-{index}"),
                &session,
                10,
                100 + index,
            ))
            .await?;
    }
    observe(&aggregator, &session).await?;

    let pages = reads_so_far(&store)?;
    store
        .append_if_absent(applied("applied-after", &session, 10, 200))
        .await?;
    observe(&aggregator, &session).await?;
    let read = reads_since(&store, pages)?;
    assert!(
        !read.is_empty() && read.iter().all(Option::is_some),
        "while the revision stands the observation reads behind its place: {read:?}"
    );

    let pages = reads_so_far(&store)?;
    store.commit_from_outside_before_reads(1, Duration::ZERO);
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        reads_since(&store, pages)?.first(),
        Some(&None),
        "a moved revision of a log that counts nothing: the member's frames are read from the \
         first"
    );
    assert_eq!(observed.attempts.len(), 6);
    Ok(())
}

/// A pass reads the log's revision more than once, and a commit of another
/// connection between two of those reads no longer fails the pass as one to
/// be run again: the frames below its place stand, so it goes on.
///
/// RED on the base: the pass ends with "retry required".
#[tokio::test]
async fn a_pass_another_connection_commits_under_goes_on() -> ConsoleLogResult<()> {
    let (_temp, runtime, service) = super::tests::build_stress_runtime(0, Duration::ZERO).await;
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    let target = AttemptReadFixture::register(&aggregator, &runtime, &session)?;
    let document = event_pass_page(&session)?;
    // The first pass stores the session's history, the second reads those
    // frames: the passes have a place in the member's frames from here on.
    for _ in 0..2 {
        script_backfill_pages(&service, [Some(document.clone())]);
        backfill_one_session_history(aggregator.inner.clone(), target.clone(), true).await?;
    }
    log.pages_read()?;

    // Every read of the revision the next pass makes finds a commit of the
    // other connection since the read before it.
    log.commits_before_revision_reads.store(8, Ordering::SeqCst);
    script_backfill_pages(&service, [Some(document)]);
    backfill_one_session_history(aggregator.inner.clone(), target, true).await?;
    assert!(
        log.commits_before_revision_reads.load(Ordering::SeqCst) < 7,
        "precondition: the pass read the revision more than once, a commit before each"
    );
    let pages = log.pages_read()?;
    assert!(
        !pages.is_empty() && pages.iter().all(Option::is_some),
        "and it read the member's frames only behind its place: {pages:?}"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// A log whose frames another holder of the file cleared can give its
/// cursors out again (a log that names no mob does), and then hold as many
/// frames of the member below a pass's place as before. The frame the pass
/// holds as its anchor says they are other frames: its key is stored at
/// another cursor now. The pass reads the member's frames from the first.
#[tokio::test]
async fn a_log_another_connection_cleared_and_filled_again_is_read_from_the_first()
-> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    let first = observe(&aggregator, &session).await?;
    log.pages_read()?;

    // The second connection clears the log and stores as many frames of
    // the member again, under the same keys, of another run and in the
    // other order: the count below the place is what it was, and the
    // anchor's key is stored, at the first cursor.
    log.other.clear_frames().await?;
    for index in (0..5).rev() {
        log.other
            .append_if_absent(applied(
                &format!("applied-{index}"),
                &session,
                11,
                100 + index,
            ))
            .await?;
    }
    assert_eq!(
        log.held
            .latest_cursor()
            .await?
            .and_then(|cursor| cursor.seq()),
        Some(first.observed_through),
        "precondition: the log ends at the cursor it ended at before"
    );
    let observed = observe(&aggregator, &session).await?;
    assert_eq!(
        log.pages_read()?.first(),
        Some(&None),
        "a log whose cursors were given out again is read from the first"
    );
    assert_eq!(
        observed.attempts,
        (100..105)
            .map(|input| attempt(11, input))
            .collect::<BTreeSet<_>>(),
        "and the observation holds the frames stored since"
    );
    Ok(())
}

/// A commit of another connection that stores no frame (a checkpoint, a
/// statistics run, a row of another table) leaves nothing behind a pass's
/// place to read. The pass asks the log for its member's count once, and is
/// kept under the revision it read then: the passes after it ask the log
/// nothing while that revision stands.
#[tokio::test]
async fn a_commit_that_stores_no_frame_is_counted_once() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let session = SessionId::new();
    for index in 0..5 {
        log.append_if_absent(applied(
            &format!("applied-{index}"),
            &session,
            10,
            100 + index,
        ))
        .await?;
    }
    observe(&aggregator, &session).await?;
    log.pages_read()?;

    let before = log.held.history_prefix_revision().await?;
    log.other
        .record_source_watermark(
            "another-runtime",
            ConsoleFrameSourceKind::SessionHistory,
            "1",
        )
        .await?;
    assert_ne!(
        log.held.history_prefix_revision().await?,
        before,
        "precondition: the second connection's commit moves the first one's revision"
    );
    let counts = log.counts.load(Ordering::SeqCst);
    observe(&aggregator, &session).await?;
    assert_eq!(
        log.counts.load(Ordering::SeqCst),
        counts + 1,
        "the observation after the commit asks the log for its member's count, once"
    );
    for _ in 0..3 {
        observe(&aggregator, &session).await?;
    }
    assert_eq!(
        log.counts.load(Ordering::SeqCst),
        counts + 1,
        "the observations after it ask for no count: the revision stands"
    );
    assert_eq!(
        log.pages_read()?,
        Vec::<Option<u64>>::new(),
        "and none of them reads a page"
    );
    Ok(())
}

/// The two changes together, as a gateway beside another holder of its
/// console log file meets them: a forced pass of a session nothing moved
/// in, after a commit of another connection that stored nothing of the
/// session's member. The pass keeps its place and what it verified there,
/// reads its member's status and ends: no document, and no page of the
/// member's frames from the first.
///
/// RED before a pass kept its place: the commit drops what the pass
/// verified, and the pass reads the session's whole document.
#[tokio::test]
async fn a_forced_pass_of_an_unchanged_session_ends_early_after_another_connections_commit()
-> ConsoleLogResult<()> {
    let durable: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let (_temp, runtime, service) = super::tests::build_stress_runtime_with_durable_runtime_store(
        0,
        Duration::ZERO,
        Some(durable.clone()),
    )
    .await;
    let session = SessionId::new();
    super::tests::commit_fixture_session_boundary(
        durable.as_ref(),
        &session.to_string(),
        "committed",
    )
    .await;
    let dir = tempfile::tempdir()?;
    let log = SharedSqliteLog::open(dir.path().join("console.sqlite"))?;
    let aggregator = MetaConsoleAggregator::new(log.clone());
    let target = AttemptReadFixture::register(&aggregator, &runtime, &session)?;
    // Built once: a message made again carries another creation time, and
    // is another document.
    let document = event_pass_page(&session)?;
    let status_reads = Arc::new(AtomicUsize::new(0));
    let pass = || {
        script_backfill_pages(&service, [Some(document.clone())]);
        let status_reads = status_reads.clone();
        backfill_one_session_history_with_refresh_observer(
            aggregator.inner.clone(),
            target.clone(),
            true,
            move |_, _, _, _| {
                status_reads.fetch_add(1, Ordering::SeqCst);
                Box::pin(std::future::ready(RefreshGate::Settled))
            },
        )
    };
    // Until a pass stores nothing: nothing of the session has moved since
    // its last pass then.
    for _ in 0..4 {
        let newest = log.held.latest_cursor().await?;
        pass().await?;
        if log.held.latest_cursor().await? == newest {
            break;
        }
    }
    let documents = service.read_calls();
    pass().await?;
    assert_eq!(
        service.read_calls(),
        documents,
        "precondition: a forced pass of the session as it stands reads no document"
    );
    log.pages_read()?;

    log.commit_of_the_other_connection(&session).await?;
    let statuses = status_reads.load(Ordering::SeqCst);
    pass().await?;
    assert_eq!(
        service.read_calls(),
        documents,
        "the pass after a commit of another connection reads no document"
    );
    assert_eq!(
        status_reads.load(Ordering::SeqCst),
        statuses + 1,
        "it asks for its member's status once"
    );
    let pages = log.pages_read()?;
    assert!(
        pages.iter().all(Option::is_some),
        "and it reads no page of its member's frames from the first: {pages:?}"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// The end of a pass a row started with
/// [`run_targeted_session_history_backfill`].
async fn targeted_pass_ended(
    pass: tokio::task::JoinHandle<ConsoleLogResult<()>>,
) -> ConsoleLogResult<()> {
    tokio::time::timeout(Duration::from_secs(30), pass)
        .await
        .map_err(|_| std::io::Error::other("a targeted pass did not end"))?
        .map_err(|error| std::io::Error::other(format!("a targeted pass did not join: {error}")))?
}

/// The history image the rows on a session's event passes read.
fn event_pass_page(
    session: &SessionId,
) -> ConsoleLogResult<meerkat_core::service::SessionHistoryPage> {
    Ok(backfill_test_page(
        session,
        &[
            Message::User(meerkat_core::types::UserMessage::compaction_summary(
                "Context from runtime.",
            )),
            assistant_message("An answer the session holds.")?,
        ],
    ))
}

/// The passes events ask of one session share one slot, forced or not: one
/// runs, and whatever is asked while it runs is answered by one pass after
/// it. A pass that is not forced (the re-drive of a member still draining
/// asks one) does not run beside the forced ones as a chain of its own.
#[tokio::test]
async fn the_passes_events_ask_of_one_session_share_one_slot() -> ConsoleLogResult<()> {
    let fixture = AttemptReadFixture::new().await?;
    let held = super::tests::HistoryReadGate::new();
    let mut reads = vec![super::tests::ScriptedHistoryRead {
        page: Some(event_pass_page(&fixture.session)?),
        gate: Some(held.clone()),
    }];
    for _ in 0..3 {
        reads.push(super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: None,
        });
    }
    fixture.service.script_history(reads);
    let reads_before = fixture.service.read_calls();
    let inner = fixture.aggregator.inner.clone();

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        fixture.target.clone(),
        true,
    ));
    held.wait_until_entered().await;
    let mut draining = fixture.target.clone();
    draining.assistant_refresh = AssistantHistoryRefreshReason::SessionBoundary {
        session_id: fixture.session.to_string(),
    };
    let unforced = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        draining,
        false,
    ));
    for _ in 0..4 {
        run_targeted_session_history_backfill(inner.clone(), fixture.target.clone(), true).await?;
    }
    // An asker the session's slot takes is answered at once. One that
    // started a chain of its own would wait behind the pass in flight: it
    // is given the time to show which it is, and no longer.
    let answered = tokio::time::Instant::now() + Duration::from_secs(2);
    while !unforced.is_finished() && tokio::time::Instant::now() < answered {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    held.release();
    targeted_pass_ended(running).await?;
    targeted_pass_ended(unforced).await?;
    assert_eq!(
        fixture.service.read_calls(),
        reads_before + 2,
        "the pass in flight and one pass after it, whoever asked"
    );
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the session's slot is free again"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The pass an event asks of a session after another waits out a floor:
/// four times as long as the pass before it took, counted from that pass's
/// end and never longer than the discovery interval. While a pass takes no
/// more than a quarter of that interval, a session whose events keep asking
/// is read a fifth of the time at most.
#[tokio::test]
async fn a_sessions_next_event_pass_waits_four_times_the_last_ones_duration() -> ConsoleLogResult<()>
{
    const HELD: Duration = Duration::from_millis(150);
    let fixture = AttemptReadFixture::new().await?;
    super::session_pass_floors::keep_for(&fixture.session.to_string());
    let first_read = super::tests::HistoryReadGate::new();
    let second_read = super::tests::HistoryReadGate::new();
    fixture.service.script_history([
        super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: Some(first_read.clone()),
        },
        super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: Some(second_read.clone()),
        },
    ]);
    let inner = fixture.aggregator.inner.clone();

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        fixture.target.clone(),
        true,
    ));
    first_read.wait_until_entered().await;
    // One more is asked while the first reads; the first then takes HELD
    // at least.
    run_targeted_session_history_backfill(inner, fixture.target.clone(), true).await?;
    tokio::time::sleep(HELD).await;
    first_read.release();
    let first_released = tokio::time::Instant::now();
    second_read.wait_until_entered().await;
    let waited = first_released.elapsed();
    second_read.release();
    targeted_pass_ended(running).await?;
    assert!(
        waited >= HELD * 4,
        "the pass after read {waited:?} after the first was let go, sooner than four times the \
         {HELD:?} the first took at least"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// A connection other than the console's own that commits to the console
/// log changes the log's revision under a pass, and the pass fails as one
/// to be run again. Its session's slot runs it again, each time after a
/// longer wait (the floor or a quarter of a second, doubled for each such
/// pass in a row), so the commits cost the session a pass per wait and not
/// a pass per commit; once they stop, one more pass reads the session and
/// the slot is free. What the passes kept of the session's attempts is not
/// touched by the changed revision: no attempt is asked about again.
#[tokio::test]
async fn a_pass_the_console_log_changed_under_is_run_again_by_its_slot_after_a_growing_wait()
-> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    // Two reads of the revision a pass, each finding a commit: six commits
    // fail three passes.
    const COMMITS: usize = 6;
    const READ_TAKES: Duration = Duration::from_millis(40);
    // The least a pass that has to be run again waits.
    const FIRST_WAIT: Duration = Duration::from_millis(250);
    let fixture = AttemptReadFixture::new().await?;
    let session = fixture.session.to_string();
    super::session_pass_floors::keep_for(&session);
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&session);
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    assert_eq!(fixture.asked(), ATTEMPTS);
    let started_before = fixture.store.pass_starts().len();

    fixture
        .store
        .commit_from_outside_before_reads(COMMITS, READ_TAKES);
    script_backfill_pages(&fixture.service, [Some(event_pass_page(&fixture.session)?)]);
    let inner = fixture.aggregator.inner.clone();
    let ended = targeted_pass_ended(tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        fixture.target.clone(),
        true,
    )))
    .await;

    let starts = fixture.store.pass_starts().split_off(started_before);
    assert_eq!(
        starts.len(),
        COMMITS / 2 + 1,
        "three passes the log changed under, and the one after the commits stopped"
    );
    let waits: Vec<Duration> = starts
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]))
        .collect();
    assert!(
        waits[0] >= READ_TAKES * 2 * 4 && waits[0] >= FIRST_WAIT,
        "the first pass took two reads and was run again {:?} after its start",
        waits[0]
    );
    assert!(
        waits[1] >= FIRST_WAIT * 2 && waits[2] >= FIRST_WAIT * 4,
        "each further pass run again waits twice as long: {waits:?}"
    );
    ended?;
    assert_eq!(
        fixture.asked(),
        ATTEMPTS,
        "no attempt is asked about again after the log's revision changed"
    );
    assert_eq!(fixture.kept(), Some(ATTEMPTS));
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the session's slot is free once a pass read it"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// The discovery sweep asks each session's slot for its pass: while a pass
/// of the session is in flight, the sweep reads the session with no pass of
/// its own beside it.
#[tokio::test]
async fn a_sweep_reads_no_session_beside_the_pass_its_slot_holds() -> ConsoleLogResult<()> {
    let fixture = AttemptReadFixture::seated().await?;
    let held = super::tests::HistoryReadGate::new();
    fixture
        .service
        .script_history([super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: Some(held.clone()),
        }]);
    let inner = fixture.aggregator.inner.clone();
    let started_before = fixture.store.pass_starts().len();

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        fixture.target.clone(),
        true,
    ));
    held.wait_until_entered().await;
    let sweep = tokio::spawn(backfill_session_history(
        inner,
        RUNTIME.to_string(),
        false,
        AssistantHistoryRefreshReason::PositiveOnly,
    ));
    // A sweep that asks the slot is answered at once, and what it asked is
    // decided a moment after. One that read the session itself would wait
    // behind the pass in flight: it is given the time to show which it is.
    let answered = tokio::time::Instant::now() + Duration::from_secs(2);
    while !sweep.is_finished() && tokio::time::Instant::now() < answered {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    held.release();
    targeted_pass_ended(running).await?;
    targeted_pass_ended(sweep).await?;
    tokio::time::timeout(
        Duration::from_secs(30),
        fixture.aggregator.history_backfill_converged(),
    )
    .await
    .map_err(|_| std::io::Error::other("the passes asked for did not all end"))?;
    assert_eq!(
        fixture.store.pass_starts().len() - started_before,
        1,
        "the sweep started no pass of the session beside the one in flight"
    );
    fixture.runtime.mob_handle().stop().await?;
    Ok(())
}

/// Wait until nothing holds the entry of a registration any more:
/// `witness` is of one of the handles every copy of the entry carries.
async fn entry_let_go(
    witness: &std::sync::Weak<dyn ConsoleVisibilityPolicy>,
) -> ConsoleLogResult<()> {
    let patience = tokio::time::Instant::now() + Duration::from_secs(30);
    while witness.upgrade().is_some() {
        if tokio::time::Instant::now() >= patience {
            return Err("an entry of the registration is still held".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

/// A slot that waits after a pass holds nothing of the pass's registration.
/// A registration's entry carries its runtime's handles, so a slot that
/// kept one through its wait would keep a runtime that was shut down alive
/// for that long, and its host could not open it again in the same process
/// until the wait ended. The entry is let go while the slot still waits.
#[tokio::test]
async fn a_slot_that_waits_after_a_pass_holds_nothing_of_its_registration() -> ConsoleLogResult<()>
{
    const PASS_TAKES: Duration = Duration::from_millis(500);
    let fixture = AttemptReadFixture::new().await?;
    super::session_pass_floors::keep_for(&fixture.session.to_string());
    let read = super::tests::HistoryReadGate::new();
    fixture
        .service
        .script_history([super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: Some(read.clone()),
        }]);
    let AttemptReadFixture {
        _temp,
        runtime,
        aggregator,
        target,
        ..
    } = fixture;
    let inner = aggregator.inner.clone();
    let slot = targeted_session_history_active_key(&target);
    let witness = Arc::downgrade(&target.entry.visibility_policy);

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        target,
        true,
    ));
    read.wait_until_entered().await;
    tokio::time::sleep(PASS_TAKES).await;
    read.release();
    // The runtime is shut down: its registration ends, and the row holds
    // no copy of its entry (the target went to the pass).
    aggregator.unregister_runtime(RUNTIME);
    entry_let_go(&witness).await?;
    assert!(
        inner
            .targeted_session_backfills
            .lock()
            .await
            .contains_key(&slot),
        "the slot let the entry go only when its wait had ended"
    );
    targeted_pass_ended(running).await?;
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the slot is free once its wait has ended"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// The pass a waiting slot owes holds nothing of its registration either,
/// and is not run for a registration that ended while the slot waited.
#[tokio::test]
async fn a_pass_owed_to_a_waiting_slot_holds_nothing_of_its_registration() -> ConsoleLogResult<()> {
    const PASS_TAKES: Duration = Duration::from_millis(500);
    let fixture = AttemptReadFixture::new().await?;
    super::session_pass_floors::keep_for(&fixture.session.to_string());
    let read = super::tests::HistoryReadGate::new();
    fixture.service.script_history([
        super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: Some(read.clone()),
        },
        super::tests::ScriptedHistoryRead {
            page: Some(event_pass_page(&fixture.session)?),
            gate: None,
        },
    ]);
    let reads_before = fixture.service.read_calls();
    let AttemptReadFixture {
        _temp,
        runtime,
        service,
        aggregator,
        target,
        ..
    } = fixture;
    let inner = aggregator.inner.clone();
    let slot = targeted_session_history_active_key(&target);
    let witness = Arc::downgrade(&target.entry.visibility_policy);

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        target.clone(),
        true,
    ));
    read.wait_until_entered().await;
    tokio::time::sleep(PASS_TAKES).await;
    read.release();
    // One more pass is asked while the slot is in use: it is owed.
    run_targeted_session_history_backfill(inner.clone(), target, true).await?;
    aggregator.unregister_runtime(RUNTIME);
    entry_let_go(&witness).await?;
    assert!(
        inner
            .targeted_session_backfills
            .lock()
            .await
            .contains_key(&slot),
        "the slot let the entry go only when its wait had ended"
    );
    targeted_pass_ended(running).await?;
    assert_eq!(
        service.read_calls(),
        reads_before + 1,
        "the pass that was owed is not run for a registration that ended"
    );
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the slot is free once its wait has ended"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// A pass the slot is to run again holds nothing of its registration while
/// the slot waits, and is not run again for a registration that ended
/// meanwhile.
#[tokio::test]
async fn a_pass_to_be_run_again_holds_nothing_of_its_registration() -> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    // Two reads of the revision a pass, each finding a commit: one pass
    // fails as one to be run again.
    const COMMITS: usize = 2;
    const READ_TAKES: Duration = Duration::from_millis(250);
    let fixture = AttemptReadFixture::new().await?;
    let session = fixture.session.to_string();
    super::session_pass_floors::keep_for(&session);
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&session);
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    let started_before = fixture.store.pass_starts().len();
    fixture
        .store
        .commit_from_outside_before_reads(COMMITS, READ_TAKES);
    script_backfill_pages(&fixture.service, [Some(event_pass_page(&fixture.session)?)]);
    let AttemptReadFixture {
        _temp,
        runtime,
        store,
        aggregator,
        target,
        ..
    } = fixture;
    let inner = aggregator.inner.clone();
    let slot = targeted_session_history_active_key(&target);
    let witness = Arc::downgrade(&target.entry.visibility_policy);

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        target,
        true,
    ));
    // The pass reads the revision twice, READ_TAKES each, and finds a
    // commit both times: it fails as one to be run again, and its slot
    // waits to run it.
    let read_twice = tokio::time::Instant::now() + Duration::from_secs(30);
    while store.outside_commits_seen.load(Ordering::SeqCst) < COMMITS {
        if tokio::time::Instant::now() >= read_twice {
            return Err("the pass did not read the revision twice".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    aggregator.unregister_runtime(RUNTIME);
    entry_let_go(&witness).await?;
    assert!(
        inner
            .targeted_session_backfills
            .lock()
            .await
            .contains_key(&slot),
        "the slot let the entry go only when its wait had ended"
    );
    targeted_pass_ended(running).await?;
    assert_eq!(
        store.pass_starts().len() - started_before,
        1,
        "the pass is not run again for a registration that ended"
    );
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the slot is free once its wait has ended"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}

/// What a slot keeps, it keeps for the registration that asked. When that
/// registration ends while the slot waits and another takes its key (a
/// runtime registered again; a mob destroyed and made again under its id),
/// the kept pass is not run for the registration that holds the key now.
#[tokio::test]
async fn a_pass_kept_for_a_registration_is_not_run_for_the_one_that_takes_its_key()
-> ConsoleLogResult<()> {
    const ATTEMPTS: usize = 3;
    const COMMITS: usize = 2;
    const READ_TAKES: Duration = Duration::from_millis(250);
    let fixture = AttemptReadFixture::new().await?;
    let session = fixture.session.to_string();
    super::session_pass_floors::keep_for(&session);
    crate::mob_handle_runtime::notice_attempt_reads::answer_finalized(&session);
    fixture.append_attempts(0, ATTEMPTS as u128).await?;
    fixture.pass().await?;
    let started_before = fixture.store.pass_starts().len();
    fixture
        .store
        .commit_from_outside_before_reads(COMMITS, READ_TAKES);
    script_backfill_pages(
        &fixture.service,
        [
            Some(event_pass_page(&fixture.session)?),
            Some(event_pass_page(&fixture.session)?),
        ],
    );
    let AttemptReadFixture {
        _temp,
        runtime,
        store,
        aggregator,
        session,
        target,
        ..
    } = fixture;
    let inner = aggregator.inner.clone();

    let running = tokio::spawn(run_targeted_session_history_backfill(
        inner.clone(),
        target,
        true,
    ));
    let read_twice = tokio::time::Instant::now() + Duration::from_secs(30);
    while store.outside_commits_seen.load(Ordering::SeqCst) < COMMITS {
        if tokio::time::Instant::now() >= read_twice {
            return Err("the pass did not read the revision twice".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The registration ends and the runtime is registered again under the
    // same key while the slot waits to run the pass again.
    aggregator.unregister_runtime(RUNTIME);
    let _successor = AttemptReadFixture::register(&aggregator, &runtime, &session)?;
    targeted_pass_ended(running).await?;
    assert_eq!(
        store.pass_starts().len() - started_before,
        1,
        "the pass kept for the registration that ended is not run for the one that holds its \
         key now"
    );
    assert!(
        inner.targeted_session_backfills.lock().await.is_empty(),
        "the slot is free once its wait has ended"
    );
    runtime.mob_handle().stop().await?;
    Ok(())
}
