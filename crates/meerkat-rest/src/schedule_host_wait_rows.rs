//! `workgraph_wait` on the REST host: the host's schedule host lends the
//! wait timer while it runs, keeps the wait runnable for itself at the typed
//! schedule routes, and a wait an agent opened ends at its deadline as one
//! turn of that agent's session.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::StatusCode;
use http_body_util::BodyExt;
use meerkat::surface::WORKGRAPH_WAIT_RUNNABLE;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{AppState, router};

const WAIT: &str = "workgraph_wait";

/// The state `rkat-rest` loads over an instance root of its own.
async fn host_state(temp: &tempfile::TempDir) -> AppState {
    AppState::load_from(temp.path().to_path_buf())
        .await
        .expect("the host loads")
}

/// Whether the tools offered over the host's WorkGraph service now hold the
/// wait.
fn wait_is_offered(state: &AppState) -> bool {
    meerkat::offered_workgraph_tools_list(&state.workgraph_service)
        .iter()
        .any(|tool| tool["name"] == WAIT)
}

/// One JSON request on `app`: the status and the body's text.
async fn send(app: &axum::Router, method: &str, uri: &str, body: Value) -> (StatusCode, String) {
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("the route answers");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("the body")
        .to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// A typed create request on the host runnable `runnable`.
fn create_on(runnable: &str) -> Value {
    json!({
        "name": "a caller's schedule",
        "trigger": {
            "type": "once",
            "due_at_utc": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
        },
        "target": { "target_kind": "host_runnable", "runnable": runnable },
        "planning_horizon_days": 1,
        "planning_horizon_occurrences": 1,
    })
}

/// The REST host lends the wait timer for exactly as long as its schedule
/// host runs: the tools offered over its WorkGraph service hold
/// `workgraph_wait` once the schedule host started, not before, and not
/// after it stopped.
#[tokio::test]
async fn the_rest_host_offers_the_wait_only_while_its_schedule_host_runs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp).await;
    assert!(
        !wait_is_offered(&state),
        "no schedule host runs yet: nothing fires a deadline"
    );

    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    assert!(
        wait_is_offered(&state),
        "the running schedule host lends the wait timer"
    );

    state.shutdown_schedule_host().await;
    assert!(
        !wait_is_offered(&state),
        "a stopped schedule host has taken its timer back"
    );
}

/// The typed schedule routes ask the host's list: `POST /schedules` and a
/// `PATCH /schedules/{id}` that retargets refuse, with HTTP 400 and by
/// name, a host runnable the host reserved in its schedule service,
/// whichever name it is. Nothing is stored, and a name the host did not
/// reserve is taken as before.
#[tokio::test]
async fn the_typed_schedule_routes_refuse_a_host_runnable_the_host_reserved() {
    const KEPT: &str = "host.kept.v1";
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp).await;
    state
        .schedule_service
        .reserve_host_runnable(meerkat::HostRunnableName::parse(KEPT).expect("runnable name"));
    let app = router(state.clone());

    let (status, body) = send(&app, "POST", "/schedules", create_on(KEPT)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains(KEPT), "{body}");
    assert!(
        state
            .schedule_service
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "nothing is stored"
    );

    let (status, body) = send(&app, "POST", "/schedules", create_on("host.other.v1")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a runnable the host did not reserve is taken as before: {body}"
    );
    let stored = state.schedule_service.list().await.expect("list schedules");
    assert_eq!(stored.len(), 1, "{stored:?}");

    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/schedules/{}", stored[0].schedule_id),
        json!({ "target": { "target_kind": "host_runnable", "runnable": KEPT } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains(KEPT), "{body}");
    let after = state
        .schedule_service
        .get(&stored[0].schedule_id)
        .await
        .expect("stored schedule");
    assert_eq!(
        serde_json::to_value(&after.target).expect("target"),
        serde_json::to_value(&stored[0].target).expect("target"),
        "a refused update changes nothing"
    );
    assert_eq!(after.revision, stored[0].revision);
    state.shutdown_schedule_host().await;
}

/// `POST /schedules` and `PATCH /schedules/{id}` refuse the wait runnable
/// with HTTP 400, naming it: a create stores nothing and an update that
/// retargets a schedule to it leaves the schedule as it was. Another host
/// runnable is taken as before, and so is an update that names no target.
/// The name is on the host's list because the REST host serves waits.
#[tokio::test]
async fn schedule_create_and_update_refuse_the_wait_runnable_on_the_rest_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp).await;
    let app = router(state.clone());

    let (status, body) = send(
        &app,
        "POST",
        "/schedules",
        create_on(WORKGRAPH_WAIT_RUNNABLE),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains(WORKGRAPH_WAIT_RUNNABLE), "{body}");
    assert!(
        state
            .schedule_service
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "nothing is stored"
    );

    let (status, body) = send(&app, "POST", "/schedules", create_on("host.other.v1")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a runnable the host did not reserve is taken as before: {body}"
    );
    let stored = state.schedule_service.list().await.expect("list schedules");
    assert_eq!(stored.len(), 1, "{stored:?}");
    let uri = format!("/schedules/{}", stored[0].schedule_id);

    let (status, body) = send(
        &app,
        "PATCH",
        &uri,
        json!({ "target": { "target_kind": "host_runnable", "runnable": WORKGRAPH_WAIT_RUNNABLE } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains(WORKGRAPH_WAIT_RUNNABLE), "{body}");
    let after = state
        .schedule_service
        .get(&stored[0].schedule_id)
        .await
        .expect("stored schedule");
    assert_eq!(
        serde_json::to_value(&after.target).expect("target"),
        serde_json::to_value(&stored[0].target).expect("target"),
        "a refused update changes nothing"
    );
    assert_eq!(after.revision, stored[0].revision);

    let (status, body) = send(&app, "PATCH", &uri, json!({ "name": "renamed" })).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an update that names no target is taken as before: {body}"
    );
    state.shutdown_schedule_host().await;
}

/// What one request of the model held: the names of the tools it was
/// offered, its last two messages, and the text of the tool answer its last
/// message carries, if it carries one.
struct SeenRequest {
    tools: Vec<String>,
    last_messages: String,
    tool_answer: Option<String>,
}

/// A model whose first request calls `workgraph_wait` on `item_id` with a
/// deadline `deadline_in` from that moment, and whose later requests answer
/// text. It keeps what every request held.
struct WaitingLlmClient {
    item_id: String,
    deadline_in: chrono::Duration,
    calls: AtomicUsize,
    seen: std::sync::Mutex<Vec<SeenRequest>>,
}

impl WaitingLlmClient {
    fn seen<T>(&self, read: impl FnOnce(&[SeenRequest]) -> T) -> T {
        read(&self.seen.lock().expect("the seen requests"))
    }

    /// How many requests ended with the wake of a wait on the item.
    fn wake_turns(&self) -> usize {
        self.seen(|seen| {
            seen.iter()
                .filter(|request| {
                    request.last_messages.contains("Your wait on work item")
                        && request.last_messages.contains(&self.item_id)
                })
                .count()
        })
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for WaitingLlmClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> std::pin::Pin<
        Box<
            dyn futures::Stream<Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>>
                + Send
                + 'a,
        >,
    > {
        let usage = || {
            Ok(meerkat_client::LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::Anthropic,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            })
        };
        let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
        self.seen
            .lock()
            .expect("the seen requests")
            .push(SeenRequest {
                tools: request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
                last_messages: {
                    // A wake's request ends with the prompt and, after it,
                    // the request-only context that holds the wake's facts.
                    let from = request.messages.len().saturating_sub(2);
                    format!("{:?}", &request.messages[from..])
                },
                tool_answer: match request.messages.last() {
                    Some(meerkat_core::Message::ToolResults { results, .. }) => {
                        results.first().map(|result| result.text_content())
                    }
                    _ => None,
                },
            });
        let events = if first {
            vec![
                Ok(meerkat_client::LlmEvent::ToolCallComplete {
                    id: "wait-for-the-item".into(),
                    name: WAIT.into(),
                    args: json!({
                        "id": self.item_id,
                        "until": "closed",
                        "deadline_at": (chrono::Utc::now() + self.deadline_in).to_rfc3339(),
                    }),
                    meta: None,
                }),
                usage(),
                Ok(meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::ToolUse,
                    ),
                }),
            ]
        } else {
            vec![
                Ok(meerkat_client::LlmEvent::TextDelta {
                    delta: "noted".into(),
                    meta: None,
                }),
                usage(),
                Ok(meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                }),
            ]
        };
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// An open item of the host's WorkGraph: its id.
async fn open_item(state: &AppState) -> String {
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &state.workgraph_service,
        "workgraph_create",
        &json!({ "title": "an item that stays open" }),
    )
    .await
    .expect("the item is created");
    created["item"]["id"]
        .as_str()
        .expect("the item's id")
        .to_string()
}

/// On the REST host through its own routes: a session created by
/// `POST /sessions` with the WorkGraph tools on is offered `workgraph_wait`
/// while the host's schedule host runs, its model's call opens a wait on an
/// open item and arms the timer, and when the deadline passes the session
/// gets exactly one further turn, whose prompt says which item and why and
/// whose request holds the wake's typed facts. Nothing stays owed and no
/// second turn follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_an_agent_opened_ends_at_its_deadline_as_exactly_one_turn_on_the_rest_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut state = host_state(&temp).await;
    let item_id = open_item(&state).await;
    let scripted = Arc::new(WaitingLlmClient {
        item_id: item_id.clone(),
        deadline_in: chrono::Duration::milliseconds(1500),
        calls: AtomicUsize::new(0),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
    state.llm_client_override = Some(client);
    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let app = router(state.clone());

    let (status, body) = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        send(
            &app,
            "POST",
            "/sessions",
            json!({
                "prompt": "Wait for the item.",
                "model": "claude-sonnet-4-5",
                "enable_workgraph": true,
            }),
        ),
    )
    .await
    .expect("the create route answers");
    assert_eq!(status, StatusCode::OK, "{body}");

    // The turn that opened the wait: the tool was offered and answered a
    // receipt that names the timer.
    scripted.seen(|seen| {
        assert!(
            seen[0].tools.iter().any(|tool| tool == WAIT),
            "the model is offered the wait: {:?}",
            seen[0].tools
        );
        assert!(
            seen.len() == 2
                && seen[1]
                    .tool_answer
                    .as_deref()
                    .is_some_and(|answer| answer.contains("timer_schedule_id")),
            "the call is answered a receipt: {:?}",
            seen.iter()
                .map(|request| &request.last_messages)
                .collect::<Vec<_>>()
        );
    });
    assert_eq!(scripted.wake_turns(), 0, "the deadline has not passed");

    // The deadline passes: one further turn.
    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    for _ in 0..1500 {
        if scripted.wake_turns() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let owed = waits.owed_wakes(None, 10).await.expect("the owed wakes");
    assert_eq!(
        scripted.wake_turns(),
        1,
        "the waiter's session gets one turn at the deadline; still owed: {:?}; the model saw {:?}",
        owed.wakes,
        scripted.seen(|seen| seen
            .iter()
            .map(|request| request.last_messages.clone())
            .collect::<Vec<_>>())
    );
    scripted.seen(|seen| {
        let wake = seen
            .iter()
            .find(|request| request.last_messages.contains("Your wait on work item"))
            .expect("the wake's request");
        assert!(
            wake.last_messages
                .contains("its deadline passed and the item was still open then"),
            "the wake says why: {}",
            wake.last_messages
        );
        assert!(
            wake.last_messages.contains("Work wait wake: ")
                && wake.last_messages.contains("deadline_passed"),
            "the turn's request holds the wake's typed facts: {}",
            wake.last_messages
        );
    });

    // Nothing stays owed, and no second turn follows.
    for _ in 0..500 {
        let owed = waits.owed_wakes(None, 10).await.expect("the owed wakes");
        if owed.wakes.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let owed = waits.owed_wakes(None, 10).await.expect("the owed wakes");
    assert!(
        owed.wakes.is_empty(),
        "nothing stays owed: {:?}",
        owed.wakes
    );
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(scripted.wake_turns(), 1, "exactly one turn");
    assert_eq!(
        scripted.calls.load(Ordering::SeqCst),
        3,
        "the call, its answer, and the wake's turn: {:?}",
        scripted.seen(|seen| seen
            .iter()
            .map(|request| request.last_messages.clone())
            .collect::<Vec<_>>())
    );
    state.shutdown_schedule_host().await;
}

/// The bound case: a wake the REST host cannot deliver is not lost. A wait
/// whose waiter is a session this host holds no record of times out at its
/// deadline, the timer's run completes, and the waiter's wake stays owed in
/// the store under its key through the host's further delivery passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_the_rest_host_cannot_deliver_stays_owed_under_its_key() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp).await;
    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let item_id = open_item(&state).await;
    let nobody = meerkat_core::SessionId::new();
    let receipt = meerkat::handle_unscoped_workgraph_tools_call(
        &state.workgraph_service,
        WAIT,
        &json!({
            "id": item_id,
            "until": "closed",
            "deadline_at": (chrono::Utc::now() + chrono::Duration::milliseconds(300)).to_rfc3339(),
            "waiter": { "kind": "session", "session_id": nobody.to_string() },
        }),
    )
    .await
    .expect("the wait is opened while the host lends its timer");
    let timer = meerkat::ScheduleId::parse(
        receipt["timer_schedule_id"]
            .as_str()
            .expect("the receipt names the timer schedule"),
    )
    .expect("timer id");

    let timer_completed = || async {
        state
            .schedule_service
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed)
    };
    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    let mut owed = Vec::new();
    for _ in 0..1500 {
        owed = waits
            .owed_wakes(None, 10)
            .await
            .expect("the owed wakes")
            .wakes;
        if !owed.is_empty() && timer_completed().await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        owed.len(),
        1,
        "the timed-out wait owes its waiter one wake: {owed:?}"
    );
    let key = owed[0].wake.wake_key.clone();
    assert!(
        timer_completed().await,
        "the timer's run completed: an undelivered wake does not fail it"
    );

    // The host delivers again and again; the wake stays owed, the same one.
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let later = waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes;
    assert_eq!(later.len(), 1, "nothing is lost: {later:?}");
    assert_eq!(later[0].wake.wake_key, key, "the same wake under its key");
    state.shutdown_schedule_host().await;
}

/// A waiter that is durably gone: a session opens a wait and is archived
/// through `DELETE /sessions/{id}` before the wait's deadline. Its wake can
/// never be delivered, and the REST host states that fact: at the deadline
/// the wake ends as undeliverable, once. It does not stay owed to be
/// delivered again for ever, and the archived session gets no turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wake_of_a_waiter_archived_before_the_deadline_ends_on_the_rest_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut state = host_state(&temp).await;
    let item_id = open_item(&state).await;
    let scripted = Arc::new(WaitingLlmClient {
        item_id: item_id.clone(),
        deadline_in: chrono::Duration::seconds(4),
        calls: AtomicUsize::new(0),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
    state.llm_client_override = Some(client);
    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let app = router(state.clone());

    let (status, body) = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        send(
            &app,
            "POST",
            "/sessions",
            json!({
                "prompt": "Wait for the item.",
                "model": "claude-sonnet-4-5",
                "enable_workgraph": true,
            }),
        ),
    )
    .await
    .expect("the create route answers");
    assert_eq!(status, StatusCode::OK, "{body}");
    let session_id =
        serde_json::from_str::<Value>(&body).expect("the created session")["session_id"]
            .as_str()
            .expect("the session's id")
            .to_string();
    let receipt: Value = serde_json::from_str(
        &scripted
            .seen(|seen| seen.get(1).and_then(|request| request.tool_answer.clone()))
            .expect("the call is answered a receipt"),
    )
    .expect("the receipt");
    let opened: meerkat::WorkWait =
        serde_json::from_value(receipt["wait"].clone()).expect("the receipt's wait");

    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/sessions/{session_id}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the session is archived: {body}");
    assert!(
        chrono::Utc::now() < opened.deadline_at,
        "the session was archived before the wait's deadline"
    );

    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    let waiter_wake = || async {
        waits
            .wait(&opened.realm_id, &opened.namespace, &opened.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored")
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter)
    };
    let mut wake = waiter_wake().await;
    for _ in 0..600 {
        if wake == meerkat::WorkWaitWakeState::Undeliverable {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        wake = waiter_wake().await;
    }
    let owed = waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes;
    eprintln!(
        "an archived waiter on the REST host: waiter_wake={wake:?} still_owed={:?} wake_turns={}",
        owed.iter()
            .map(|owed| owed.wake.wake_key.clone())
            .collect::<Vec<_>>(),
        scripted.wake_turns()
    );
    assert_eq!(
        wake,
        meerkat::WorkWaitWakeState::Undeliverable,
        "the wake of an archived waiter ends; it does not stay owed"
    );
    assert!(owed.is_empty(), "nothing stays owed: {owed:?}");
    assert_eq!(
        scripted.wake_turns(),
        0,
        "the archived session gets no turn"
    );
    state.shutdown_schedule_host().await;
}

/// A model that answers text to every request and keeps what each held.
/// It counts the wake of any wait as a wake turn.
fn answering_client() -> Arc<WaitingLlmClient> {
    Arc::new(WaitingLlmClient {
        item_id: String::new(),
        deadline_in: chrono::Duration::zero(),
        // Past its first request, the one that would open a wait.
        calls: AtomicUsize::new(1),
        seen: std::sync::Mutex::new(Vec::new()),
    })
}

/// Open a wait on `item_id` for `waiter` that times out `deadline_in_ms`
/// from now; returns the wait and its timer schedule.
async fn wait_for_session(
    state: &AppState,
    item_id: &str,
    waiter: &meerkat_core::SessionId,
    deadline_in_ms: i64,
) -> (meerkat::WorkWait, meerkat::ScheduleId) {
    let receipt = meerkat::handle_unscoped_workgraph_tools_call(
        &state.workgraph_service,
        WAIT,
        &json!({
            "id": item_id,
            "until": "closed",
            "deadline_at": (chrono::Utc::now() + chrono::Duration::milliseconds(deadline_in_ms)).to_rfc3339(),
            "waiter": { "kind": "session", "session_id": waiter.to_string() },
        }),
    )
    .await
    .expect("the wait is opened while the host lends its timer");
    let wait = serde_json::from_value(receipt["wait"].clone()).expect("the receipt's wait");
    let timer = meerkat::ScheduleId::parse(
        receipt["timer_schedule_id"]
            .as_str()
            .expect("the receipt names the timer schedule"),
    )
    .expect("timer id");
    (wait, timer)
}

/// The wait as the store holds it now.
async fn stored_wait(state: &AppState, opened: &meerkat::WorkWait) -> meerkat::WorkWait {
    meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()))
        .wait(&opened.realm_id, &opened.namespace, &opened.wait_id)
        .await
        .expect("read the wait")
        .expect("the wait is stored")
}

/// When the pending occurrence of the carrier the host armed for `wait` is
/// due, read with the host's own authority; `None` when the wait names no
/// carrier or its carrier has no pending occurrence.
async fn carrier_due(
    state: &AppState,
    wait: &meerkat::WorkWait,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let carrier = meerkat::ScheduleId::parse(wait.wake_carrier_schedule_id.as_deref()?).ok()?;
    state
        .schedule_service
        .list_occurrences(&carrier)
        .await
        .expect("the carrier's occurrences")
        .into_iter()
        .filter(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Pending)
        .map(|occurrence| occurrence.due_at_utc)
        .max()
}

/// A help session's tools exist only in the live session `POST /help`
/// built. While the host holds that session live, the wake of a wait it
/// waits on is delivered to it as a turn, like any session's. Once the live
/// session and its runtime are gone, the host holds the help session only
/// as a stored record, never delivers a wake to it, and states so: at the
/// deadline the session gets no turn, the waiter's wake stays owed, and the
/// wait's carrier is armed for the deadline plus the age at which such a
/// wake ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_help_sessions_wake_is_delivered_live_and_stays_owed_and_ages_cold_on_the_rest_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut state = host_state(&temp).await;
    let model = answering_client();
    state.llm_client_override = Some(model.clone() as Arc<dyn meerkat_client::LlmClient>);
    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let app = router(state.clone());

    let (status, body) = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        send(
            &app,
            "POST",
            "/help",
            json!({ "question": "How do I add an MCP server?" }),
        ),
    )
    .await
    .expect("the help route answers");
    assert_eq!(status, StatusCode::OK, "{body}");
    let help: Value = serde_json::from_str(&body).expect("the help answer");
    let help_session =
        meerkat_core::SessionId::parse(help["session_id"].as_str().expect("the help session's id"))
            .expect("a session id");

    // Live: the host that holds the help session live delivers its wake.
    let live_item = open_item(&state).await;
    let (live_wait, _) = wait_for_session(&state, &live_item, &help_session, 300).await;
    for _ in 0..1500 {
        if model.wake_turns() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        model.wake_turns(),
        1,
        "the live help session gets its wake as a turn"
    );
    let mut live_wake = stored_wait(&state, &live_wait)
        .await
        .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    for _ in 0..500 {
        if live_wake == meerkat::WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        live_wake = stored_wait(&state, &live_wait)
            .await
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    }
    assert_eq!(
        live_wake,
        meerkat::WorkWaitWakeState::Delivered,
        "the wake of a live help session is delivered"
    );

    // Cold: the live session and its runtime are gone; the stored record
    // stays.
    state
        .session_service
        .discard_live_session(&help_session)
        .await
        .expect("discard the live session");
    if let Some(registration) = state
        .runtime_adapter
        .current_session_registration_witness(&help_session)
        .await
    {
        state
            .runtime_adapter
            .unregister_session_registration_until_terminal_if_current(&registration)
            .await
            .expect("the runtime registration's teardown reaches its end");
    }
    let cold_item = open_item(&state).await;
    let (cold_wait, timer) = wait_for_session(&state, &cold_item, &help_session, 300).await;
    for _ in 0..1500 {
        let completed = state
            .schedule_service
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed);
        let wake = stored_wait(&state, &cold_wait)
            .await
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
        if completed && wake != meerkat::WorkWaitWakeState::NotOwed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The host's further delivery passes.
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let wait = stored_wait(&state, &cold_wait).await;
    let wake = wait.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    let due = carrier_due(&state, &wait).await;
    eprintln!(
        "a cold help session on the REST host: waiter_wake={wake:?} carrier={:?} carrier_due={due:?} deadline={}",
        wait.wake_carrier_schedule_id, cold_wait.deadline_at
    );
    assert_eq!(
        wake,
        meerkat::WorkWaitWakeState::Owed,
        "the wake of a help session this host holds only as a stored record stays owed"
    );
    let age = chrono::Duration::from_std(meerkat::WORK_WAIT_OWNER_NOT_FOUND_AGE)
        .expect("the age fits a chrono duration");
    assert!(
        due.is_some_and(|due| (due - (cold_wait.deadline_at + age)).num_seconds().abs() <= 1),
        "the wait's carrier is armed for the deadline plus the age: due {due:?}, deadline {}",
        cold_wait.deadline_at
    );
    assert_eq!(
        model.wake_turns(),
        1,
        "the help session gets no turn once this host holds it only as a stored record"
    );
    state.shutdown_schedule_host().await;
}

/// What a row's own thread logged, at every level, while the row ran.
#[derive(Clone, Default)]
struct CapturedLog(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("the captured log")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl CapturedLog {
    /// Capture this thread's log from here on, without times.
    fn start() -> (Self, tracing::Dispatch, tracing::subscriber::DefaultGuard) {
        use tracing_subscriber::util::SubscriberInitExt;
        let log = Self::default();
        let writer = log.clone();
        // A second registered dispatch keeps callsite interest from being
        // cached as `never` by threads without a subscriber.
        let anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let guard = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .finish()
            .set_default();
        (log, anchor, guard)
    }

    /// Forget what was captured so far.
    fn clear(&self) {
        self.0.lock().expect("the captured log").clear();
    }

    /// Take what was captured since the last take: the lines that name `id`,
    /// with the id replaced.
    fn take_lines_naming(&self, id: &str) -> Vec<String> {
        let bytes = std::mem::take(&mut *self.0.lock().expect("the captured log"));
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter(|line| line.contains(id))
            .map(|line| line.replace(id, "ID"))
            .collect()
    }
}

/// A schedule the host keeps as its own (the carrier of a wait's wakes, on
/// `meerkat.workgraph.wait.carrier.v1`) is not a caller's to see or change
/// at the typed schedule routes. `GET /schedules` leaves it out.
/// `GET`, `PATCH` and `DELETE /schedules/{id}` and the pause and resume
/// routes answer exactly as for an id that names nothing (the same status
/// and, the id aside, the same body) and leave the schedule as it was;
/// `GET /schedules/{id}/occurrences` answers what it answers for such an
/// id. `POST /schedules` on the carrier's runnable is refused by name. The
/// host's own delete, through its service, works.
///
/// What a route logs says no more than its answer: the log lines that name
/// the schedule's id are the same for the host's own schedule as for an id
/// that names nothing, once the id is replaced on both sides, or there is
/// none in both.
#[tokio::test]
async fn the_typed_schedule_routes_keep_the_hosts_own_schedules_from_a_caller() {
    use meerkat::surface::WORKGRAPH_WAIT_CARRIER_RUNNABLE;

    let (log, _anchor, _capture) = CapturedLog::start();
    tracing::debug!("the capture reads this thread's log");
    assert_eq!(
        log.take_lines_naming("the capture reads").len(),
        1,
        "the row captures what its thread logs"
    );
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp).await;
    state
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let app = router(state.clone());
    let service = &state.schedule_service;
    let request: meerkat::CreateScheduleRequest =
        serde_json::from_value(create_on(WORKGRAPH_WAIT_CARRIER_RUNNABLE)).expect("create request");
    let own = service
        .create(request)
        .await
        .expect("the host's own schedule, through its service");
    assert!(
        service.is_host_owned(&own),
        "a host that serves waits keeps the carrier's runnable as its own"
    );
    let (status, body) = send(&app, "POST", "/schedules", create_on("host.other.v1")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let own_id = own.schedule_id.to_string();
    let unknown_id = meerkat::ScheduleId::new().to_string();

    let (status, listed) = send(&app, "GET", "/schedules", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        !listed.contains(&own_id) && !listed.contains(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
        "the host's own schedule is not listed: {listed}"
    );
    assert!(
        listed.contains("host.other.v1"),
        "a caller's schedule is listed: {listed}"
    );

    let mut differing: Vec<String> = Vec::new();
    let doors: [(&str, &str, Value, bool); 6] = [
        ("GET", "", json!({}), true),
        ("PATCH", "", json!({ "name": "renamed by a caller" }), true),
        ("POST", "/pause", json!({}), true),
        ("POST", "/resume", json!({}), true),
        ("DELETE", "", json!({}), true),
        ("GET", "/occurrences", json!({}), false),
    ];
    for (method, suffix, body, refused) in doors {
        log.clear();
        let (own_status, own_body) = send(
            &app,
            method,
            &format!("/schedules/{own_id}{suffix}"),
            body.clone(),
        )
        .await;
        let own_log = log.take_lines_naming(&own_id);
        let (unknown_status, unknown_body) = send(
            &app,
            method,
            &format!("/schedules/{unknown_id}{suffix}"),
            body,
        )
        .await;
        let unknown_log = log.take_lines_naming(&unknown_id);
        if own_status != unknown_status
            || own_body.replace(&own_id, "ID") != unknown_body.replace(&unknown_id, "ID")
        {
            differing.push(format!(
                "{method} /schedules/ID{suffix}: the host's own schedule answers {own_status} {own_body}, an id that names nothing {unknown_status} {unknown_body}"
            ));
        }
        if own_log != unknown_log {
            differing.push(format!(
                "{method} /schedules/ID{suffix}: the log names the host's own schedule in {own_log:#?}, an id that names nothing in {unknown_log:#?}"
            ));
        }
        if refused {
            assert_eq!(
                unknown_status,
                StatusCode::NOT_FOUND,
                "{method} {suffix}: an id that names nothing is not found: {unknown_body}"
            );
        }
    }
    let after = service
        .get(&own.schedule_id)
        .await
        .expect("the host reads its own schedule");
    eprintln!(
        "the host's own schedule at the REST routes: differing={differing:#?} revision {:?} -> {:?} phase {:?}",
        own.revision, after.revision, after.phase
    );
    assert!(differing.is_empty(), "{differing:#?}");
    assert_eq!(
        after.revision, own.revision,
        "no route changed the schedule"
    );
    assert_eq!(after.phase, own.phase, "no route paused or deleted it");

    let (status, body) = send(
        &app,
        "POST",
        "/schedules",
        create_on(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains(WORKGRAPH_WAIT_CARRIER_RUNNABLE), "{body}");

    service
        .delete(&own.schedule_id)
        .await
        .expect("the host deletes its own schedule");
    state.shutdown_schedule_host().await;
}
