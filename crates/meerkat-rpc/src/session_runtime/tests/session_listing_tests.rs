//! A first turn keeps its staged slot until completion, although the service
//! has already published the session. Lists must project that identity once.

use super::*;

const LIST_DEADLINE: Duration = Duration::from_secs(10);

fn labels(value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("listing".to_string(), value.to_string())])
}

struct HeldFirstTurn {
    id: SessionId,
    release: Arc<Notify>,
    task: tokio::task::JoinHandle<Result<RunResult, RpcError>>,
    _events: mpsc::Receiver<EventEnvelope<AgentEvent>>,
}

impl HeldFirstTurn {
    async fn start(runtime: &Arc<SessionRuntime>) -> Self {
        let (build, calls, release) = blocking_build_config();
        let id = runtime
            .create_session(build, Some(labels("shared")), None, Vec::new())
            .await
            .expect("stage the session before its first turn");
        assert!(
            runtime
                .service
                .session_summary(&id)
                .await
                .expect("summary")
                .is_none(),
            "the session starts staged-only"
        );
        let staged = runtime
            .list_sessions_rich(SessionQuery::default())
            .await
            .expect("list before the first turn");
        let staged = staged
            .iter()
            .find(|row| row.session_id == id)
            .expect("staged row");
        assert!(!staged.is_active);
        assert_eq!(staged.message_count, 0);

        let (event_tx, events) = mpsc::channel(100);
        let running = Arc::clone(runtime);
        let running_id = id.clone();
        let task = tokio::spawn(async move {
            running
                .start_turn(
                    &running_id,
                    "first turn".into(),
                    event_tx,
                    None,
                    None,
                    None,
                    None,
                )
                .await
        });
        calls.wait_for(1, "the held first turn").await;
        assert!(
            runtime.staged_sessions.contains(&id).await,
            "the first turn still owns its staged slot"
        );
        let summary = runtime
            .service
            .session_summary(&id)
            .await
            .expect("summary")
            .expect("the service already published the session");
        assert!(summary.is_active);
        Self {
            id,
            release,
            task,
            _events: events,
        }
    }

    async fn finish(self, runtime: &SessionRuntime) {
        self.release.notify_one();
        tokio::time::timeout(LIST_DEADLINE, self.task)
            .await
            .expect("first turn finishes")
            .expect("turn task")
            .expect("first turn succeeds");
        assert!(
            !runtime.staged_sessions.contains(&self.id).await,
            "the completed first turn removes its staged slot"
        );
    }
}

async fn rich_list(
    runtime: &SessionRuntime,
    query: SessionQuery,
) -> Vec<meerkat_contracts::WireSessionSummary> {
    tokio::time::timeout(LIST_DEADLINE, runtime.list_sessions_rich(query))
        .await
        .expect("listing must not wait for the held turn")
        .expect("list succeeds")
}

async fn compact_list(runtime: &SessionRuntime, query: SessionQuery) -> Vec<SessionInfo> {
    tokio::time::timeout(LIST_DEADLINE, runtime.list_sessions(query))
        .await
        .expect("listing must not wait for the held turn")
        .expect("list succeeds")
}

enum ListedRows {
    Rich(Vec<meerkat_contracts::WireSessionSummary>),
    Compact(Vec<SessionInfo>),
}

async fn held_first_turn_is_listed_once(rich: bool, filtered: bool) {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = make_runtime(temp_factory(&temp), 4);
    let held = HeldFirstTurn::start(&runtime).await;
    let expected = runtime
        .service
        .session_summary(&held.id)
        .await
        .expect("summary")
        .expect("service row");
    let query = SessionQuery {
        labels: filtered.then(|| labels("shared")),
        ..Default::default()
    };
    let actual = if rich {
        ListedRows::Rich(rich_list(&runtime, query).await)
    } else {
        ListedRows::Compact(compact_list(&runtime, query).await)
    };
    let id = held.id.clone();
    held.finish(&runtime).await;
    let after = rich_list(&runtime, SessionQuery::default()).await;
    assert_eq!(
        after.iter().filter(|row| row.session_id == id).count(),
        1,
        "the finished session remains service-only"
    );

    match actual {
        ListedRows::Rich(rows) => assert_eq!(
            serde_json::to_value(rows).expect("rich list JSON"),
            serde_json::to_value(vec![meerkat_contracts::WireSessionSummary::from(expected)])
                .expect("service wire row"),
            "the service row wins while the first turn retains its staged slot"
        ),
        ListedRows::Compact(rows) => assert_eq!(
            rows,
            vec![SessionInfo {
                session_id: expected.session_id,
                state: SessionState::Running,
                labels: expected.labels,
            }],
            "the service row wins while the first turn retains its staged slot"
        ),
    }
}

#[tokio::test]
async fn compact_list_deduplicates_a_held_first_turn() {
    held_first_turn_is_listed_once(false, false).await;
}

#[tokio::test]
async fn compact_filtered_list_deduplicates_a_held_first_turn() {
    held_first_turn_is_listed_once(false, true).await;
}

#[tokio::test]
async fn rich_list_deduplicates_a_held_first_turn() {
    held_first_turn_is_listed_once(true, false).await;
}

#[tokio::test]
async fn rich_filtered_list_deduplicates_a_held_first_turn() {
    held_first_turn_is_listed_once(true, true).await;
}

async fn create_service_only(
    runtime: &SessionRuntime,
    named: BTreeMap<String, String>,
) -> SessionId {
    let mut request = service_create_request(mock_build_config(), InitialTurnPolicy::Defer);
    request.labels = Some(named);
    runtime
        .service
        .create_session(request)
        .await
        .expect("create service-only session")
        .session_id
}

#[tokio::test]
async fn pagination_counts_each_identity_once_across_the_staged_service_boundary() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = make_runtime(temp_factory(&temp), 6);
    let pending = runtime
        .create_session(
            mock_build_config(),
            Some(labels("shared")),
            None,
            Vec::new(),
        )
        .await
        .expect("staged-only session");
    let held = HeldFirstTurn::start(&runtime).await;
    let service_only = create_service_only(&runtime, labels("shared")).await;
    assert!(!runtime.staged_sessions.contains(&service_only).await);
    let service = runtime
        .service
        .list(SessionQuery::default())
        .await
        .expect("service ordering");
    let expected: Vec<_> = std::iter::once(pending)
        .chain(service.into_iter().map(|row| row.session_id))
        .collect();
    assert_eq!(expected.len(), 3);

    let mut observations = Vec::new();
    for (offset, limit) in [(0, 2), (1, 1), (2, 2), (1, 0), (usize::MAX, 1)] {
        for filtered in [false, true] {
            let query = || SessionQuery {
                offset: Some(offset),
                limit: Some(limit),
                labels: filtered.then(|| labels("shared")),
            };
            let rich = rich_list(&runtime, query())
                .await
                .into_iter()
                .map(|row| row.session_id)
                .collect::<Vec<_>>();
            let compact = compact_list(&runtime, query())
                .await
                .into_iter()
                .map(|row| row.session_id)
                .collect::<Vec<_>>();
            observations.push((offset, limit, filtered, rich, compact));
        }
    }
    held.finish(&runtime).await;
    for (offset, limit, filtered, rich, compact) in observations {
        let page: Vec<_> = expected.iter().skip(offset).take(limit).cloned().collect();
        assert_eq!(
            rich, page,
            "rich offset={offset} limit={limit} filtered={filtered}"
        );
        assert_eq!(
            compact, page,
            "compact offset={offset} limit={limit} filtered={filtered}"
        );
    }
}

#[tokio::test]
async fn label_filter_applies_to_the_service_winner_even_when_only_staged_labels_match() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = make_runtime(temp_factory(&temp), 4);
    let id = create_service_only(&runtime, labels("service")).await;
    let identity = runtime
        .service
        .live_session_llm_identity(&id)
        .await
        .expect("service identity");
    // Deliberately different projections isolate label precedence. This
    // fixture does not claim that a normal first turn changes its labels.
    let slot = StagedSlot::new_staged(
        &id,
        mock_build_config(),
        identity,
        Some(labels("staged")),
        None,
        Vec::new(),
        1,
        1,
        false,
    )
    .expect("valid staged projection");
    runtime
        .staged_sessions
        .stage(id.clone(), slot)
        .await
        .expect("install the colliding staged projection");
    for value in ["staged", "service"] {
        let query = || SessionQuery {
            labels: Some(labels(value)),
            limit: Some(1),
            offset: None,
        };
        let rich = rich_list(&runtime, query()).await;
        let compact = compact_list(&runtime, query()).await;
        if value == "staged" {
            assert!(
                rich.is_empty(),
                "staged labels must not resurrect a filtered-out service row"
            );
            assert!(compact.is_empty(), "compact lists use the same winner");
        } else {
            assert_eq!(rich.len(), 1);
            assert_eq!(compact.len(), 1);
            assert_eq!(rich[0].session_id, id);
            assert_eq!(compact[0].session_id, id);
            assert_eq!(rich[0].labels, labels("service"));
            assert_eq!(compact[0].labels, labels("service"));
        }
    }
}

#[tokio::test]
async fn list_and_own_entry_errors_are_not_hidden_by_a_full_staged_page() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (runtime, store) = make_runtime_with_failing_runtime_store(temp_factory(&temp), 4);
    let id = runtime
        .create_session(mock_build_config(), None, None, Vec::new())
        .await
        .expect("staged-only session");
    for rich in [false, true] {
        for own_entry in [false, true] {
            if own_entry {
                *store
                    .fail_catalog_entry_read_of
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(meerkat_runtime::LogicalRuntimeId::for_session(&id));
            } else {
                store.fail_next_catalog_read();
            }
            let query = SessionQuery {
                limit: Some(1),
                ..Default::default()
            };
            let error = if rich {
                runtime
                    .list_sessions_rich(query)
                    .await
                    .expect_err("a failed catalog read cannot return a staged-only success")
            } else {
                runtime
                    .list_sessions(query)
                    .await
                    .expect_err("compact list propagates the same catalog failure")
            };
            assert_eq!(error.code, error::INTERNAL_ERROR);
            assert!(error.message.contains("forced runtime catalog failure"));
        }
    }
}
