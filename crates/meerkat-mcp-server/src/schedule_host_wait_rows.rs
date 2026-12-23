//! `workgraph_wait` on the MCP server host: its schedule host lends the
//! wait timer while it runs and delivers a wait's wake to the session of
//! the host's own agent that opened it. A caller of the server opens no
//! wait: the tool is not on the server's list and a call of it is refused.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat::surface::WORKGRAPH_WAIT_RUNNABLE;
use meerkat_core::{RealmSelection, RuntimeBootstrap};
use serde_json::{Value, json};

use crate::{MeerkatMcpState, handle_tools_call, mcp_tool_request_lifecycle};

const WAIT: &str = "workgraph_wait";

/// The state `rkat-mcp` composes over a realm of its own, with `client` as
/// the model of every session it runs.
async fn host_state(
    temp: &tempfile::TempDir,
    client: Arc<dyn meerkat::LlmClient>,
) -> MeerkatMcpState {
    let mut bootstrap = RuntimeBootstrap::default();
    bootstrap.realm.selection = RealmSelection::Explicit {
        realm_id: "mcp-workgraph-wait".into(),
    };
    bootstrap.realm.state_root = Some(temp.path().join("realms"));
    bootstrap.context.user_config_root = Some(temp.path().join("user"));
    MeerkatMcpState::new_with_bootstrap_options_and_llm(bootstrap, false, Some(client), None)
        .await
        .expect("the host composes")
}

/// Stop the host's schedule host, as the state's drop does.
async fn stop_schedule_host(state: &MeerkatMcpState) {
    let handle = state
        .schedule_host
        .lock()
        .expect("the schedule host slot")
        .take();
    if let Some(handle) = handle {
        handle.shutdown().await;
    }
}

/// Setup must finish before the real deadline admission and archive checks.
/// The rows below drive the timer explicitly, so this is no wall-clock wait.
const SETUP_DEADLINE: chrono::Duration = chrono::Duration::hours(1);

/// Take over the host's real schedule store after setup, with its MCP delivery
/// adapter observing the wait at its deadline. The ordinary host admitted the
/// wait and armed this timer; stopping it releases its executor lease and keeps
/// its background passes from observing the deadline ahead of our occurrence.
async fn driver_at_wait_deadline(
    state: &MeerkatMcpState,
    opened: &meerkat::WorkWait,
    timer: &meerkat::ScheduleId,
) -> meerkat::ScheduleDriver {
    stop_schedule_host(state).await;
    assert!(
        chrono::Utc::now() < opened.deadline_at,
        "setup completed before the admitted deadline"
    );
    assert_eq!(
        stored_wait(state, opened).await.status,
        meerkat::WorkWaitStatus::Waiting,
        "setup did not already end the wait"
    );
    let armed = state
        .schedule_service
        .get(timer)
        .await
        .expect("the host armed its timer");
    assert_eq!(
        armed.trigger,
        meerkat::TriggerSpec::Once {
            due_at_utc: opened.due_at(),
        },
        "the real timer was armed for the instant the admitted wait counts as due"
    );
    // The wait machine rounds deadlines up to a whole millisecond and
    // observations down, so observe beyond that boundary, not inside it.
    let after_deadline = opened.deadline_at + chrono::Duration::milliseconds(1);
    let session_host = Arc::new(super::McpScheduleTargetAdapter::new(
        super::McpScheduleContext::from_state(state),
    ));
    let adapter = Arc::new(
        state
            .schedule_target_adapter(session_host)
            .with_workgraph_waits_observed_by(
                Arc::clone(state.workgraph_service.store()),
                Arc::new(move || after_deadline),
            ),
    );
    meerkat::ScheduleDriver::new(
        state.schedule_service.clone(),
        state.schedule_service.store(),
        adapter.clone(),
        adapter,
        state.schedule_owner_id(),
        meerkat::ScheduleDriverConfig::default(),
    )
}

/// Make this timer due through the host's schedule API, then claim and deliver
/// its new occurrence through the real driver. The observation clock above
/// controls WorkGraph only: SQLite still judges due-ness with its own clock.
/// Redefining the trigger supersedes the old pending occurrence; require the
/// new revision to complete, with the timer's target unchanged.
async fn complete_timer_occurrence(
    state: &MeerkatMcpState,
    driver: &meerkat::ScheduleDriver,
    timer: &meerkat::ScheduleId,
) -> meerkat::Occurrence {
    let before = state
        .schedule_service
        .get(timer)
        .await
        .expect("read the timer");
    let due = state
        .schedule_service
        .update(
            timer,
            meerkat::UpdateScheduleRequest {
                expected_revision: Some(before.revision),
                trigger: Some(meerkat::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("the host makes its timer due");
    assert_eq!(due.revision.0, before.revision.0 + 1);
    assert_eq!(due.target, before.target, "the real wait runnable is kept");
    assert_eq!(
        due.config.commissioning_agent, before.config.commissioning_agent,
        "the host's commissioning authority is kept"
    );
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            driver.tick_once().await.expect("drive the real timer");
            let occurrences = state
                .schedule_service
                .list_occurrences(timer)
                .await
                .expect("the timer's occurrences");
            if let Some(fired) = occurrences.into_iter().find(|occurrence| {
                occurrence.schedule_revision == due.revision
                    && occurrence.phase == meerkat::OccurrencePhase::Completed
            }) {
                return fired;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the new timer occurrence completes")
}

/// Whether the tools offered to the host's own agents over its WorkGraph
/// service now hold the wait.
fn wait_is_offered_to_agents(state: &MeerkatMcpState) -> bool {
    meerkat::offered_workgraph_tools_list(&state.workgraph_service)
        .iter()
        .any(|tool| tool["name"] == WAIT)
}

/// Whether the server's list for its callers holds the wait.
fn wait_is_listed_for_callers(state: &MeerkatMcpState) -> bool {
    state
        .advertised_tools_list()
        .iter()
        .any(|tool| tool["name"] == WAIT)
}

/// What one request of the model held: the names of the tools it was
/// offered, its last two messages, and the text of the tool answer its last
/// message carries, if it carries one.
struct SeenRequest {
    tools: Vec<String>,
    last_messages: String,
    tool_answer: Option<String>,
}

/// A model whose first request calls `workgraph_wait` on the item it is
/// given with a deadline `deadline_in` from that moment, and whose later
/// requests answer text. It keeps what every request held. Until it is
/// given an item it answers text.
struct WaitingLlmClient {
    item_id: std::sync::Mutex<Option<String>>,
    deadline_in: chrono::Duration,
    calls: AtomicUsize,
    seen: std::sync::Mutex<Vec<SeenRequest>>,
}

impl WaitingLlmClient {
    fn new(deadline_in: chrono::Duration) -> Arc<Self> {
        Arc::new(Self {
            item_id: std::sync::Mutex::new(None),
            deadline_in,
            calls: AtomicUsize::new(0),
            seen: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn wait_for(&self, item_id: &str) {
        *self.item_id.lock().expect("the item") = Some(item_id.to_string());
    }

    fn seen<T>(&self, read: impl FnOnce(&[SeenRequest]) -> T) -> T {
        read(&self.seen.lock().expect("the seen requests"))
    }

    /// How many requests ended with the wake of a wait.
    fn wake_turns(&self) -> usize {
        self.seen(|seen| {
            seen.iter()
                .filter(|request| request.last_messages.contains("Your wait on work item"))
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
        let item_id = self.item_id.lock().expect("the item").clone();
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
        let events = match item_id {
            Some(item_id) if first => vec![
                Ok(meerkat_client::LlmEvent::ToolCallComplete {
                    id: "wait-for-the-item".into(),
                    name: WAIT.into(),
                    args: json!({
                        "id": item_id,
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
            ],
            _ => vec![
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
            ],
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
async fn open_item(state: &MeerkatMcpState) -> String {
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

/// The MCP host lends the wait timer for exactly as long as its schedule
/// host runs: the tools offered to its own agents hold `workgraph_wait`
/// while the schedule host runs (the host starts it when it composes), not
/// after it stopped, and again once it runs again. The server's list for
/// its callers holds the tool at no time, and the tool has no lifecycle a
/// caller's call could be admitted under.
#[tokio::test]
async fn the_mcp_host_offers_the_wait_to_its_agents_only_while_its_schedule_host_runs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp, WaitingLlmClient::new(chrono::Duration::seconds(1))).await;
    assert!(
        wait_is_offered_to_agents(&state),
        "the running schedule host lends the wait timer"
    );
    assert!(!wait_is_listed_for_callers(&state));

    stop_schedule_host(&state).await;
    assert!(
        !wait_is_offered_to_agents(&state),
        "a stopped schedule host has taken its timer back"
    );

    state
        .start_schedule_host()
        .expect("start the schedule host again");
    assert!(wait_is_offered_to_agents(&state));
    assert!(!wait_is_listed_for_callers(&state));
    assert_eq!(
        mcp_tool_request_lifecycle(WAIT),
        None,
        "a caller's call of the wait has no lifecycle to run under"
    );
    stop_schedule_host(&state).await;
}

/// A caller of the server opens no wait. While the host lends its timer to
/// its own agents, a caller's `workgraph_wait` call is refused as an
/// unknown tool and no wait is stored, and a caller's schedule on the wait
/// runnable is refused through the schedule tools with invalid params that
/// name it. The released WorkGraph tools answer the caller as before.
#[tokio::test]
async fn a_callers_wait_is_refused_on_the_mcp_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp, WaitingLlmClient::new(chrono::Duration::seconds(1))).await;
    assert!(wait_is_offered_to_agents(&state));

    let created = handle_tools_call(
        &state,
        "workgraph_create",
        &json!({ "title": "an item a caller made" }),
    )
    .await
    .expect("a released WorkGraph tool answers the caller as before");
    let created = created.to_string();
    assert!(created.contains("an item a caller made"), "{created}");
    let item_id = open_item(&state).await;

    let refused = handle_tools_call(
        &state,
        WAIT,
        &json!({
            "id": item_id,
            "until": "closed",
            "deadline_at": (chrono::Utc::now() + chrono::Duration::seconds(1)).to_rfc3339(),
            "waiter": {
                "kind": "session",
                "session_id": meerkat_core::SessionId::new().to_string(),
            },
        }),
    )
    .await
    .expect_err("a caller's wait is refused");
    assert_eq!(refused.code, -32601, "{}", refused.message);
    assert!(
        refused.message.contains("Unknown tool"),
        "{}",
        refused.message
    );
    assert!(
        state
            .schedule_service
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "no timer was armed: no wait was opened"
    );

    let refused = handle_tools_call(
        &state,
        "meerkat_schedule_create",
        &json!({
            "name": "a caller's schedule",
            "trigger": {
                "type": "once",
                "due_at_utc": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
            },
            "target": { "target_kind": "host_runnable", "runnable": WORKGRAPH_WAIT_RUNNABLE },
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1,
        }),
    )
    .await
    .expect_err("a caller's schedule on the wait runnable is refused");
    assert_eq!(refused.code, -32602, "{}", refused.message);
    assert!(
        refused.message.contains(WORKGRAPH_WAIT_RUNNABLE),
        "{}",
        refused.message
    );
    assert!(
        state
            .schedule_service
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "nothing is stored"
    );
    stop_schedule_host(&state).await;
}

/// On the MCP host through its own `meerkat_run` tool: a session run with
/// the WorkGraph tools on is offered `workgraph_wait` while the host's
/// schedule host runs, its model's call opens a wait on an open item and
/// arms the timer, and when the deadline passes the session gets exactly
/// one further turn, whose prompt says which item and why and whose request
/// holds the wake's typed facts. Nothing stays owed and no second turn
/// follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_an_agent_opened_ends_at_its_deadline_as_exactly_one_turn_on_the_mcp_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let scripted = WaitingLlmClient::new(chrono::Duration::milliseconds(1500));
    let state = host_state(&temp, scripted.clone()).await;
    let item_id = open_item(&state).await;
    scripted.wait_for(&item_id);

    tokio::time::timeout(
        std::time::Duration::from_mins(1),
        handle_tools_call(
            &state,
            "meerkat_run",
            &json!({
                "prompt": "Wait for the item.",
                "model": "claude-sonnet-4-5",
                "provider": "anthropic",
                "enable_workgraph": true,
            }),
        ),
    )
    .await
    .expect("meerkat_run answers")
    .expect("meerkat_run succeeds");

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
            wake.last_messages.contains(&item_id)
                && wake
                    .last_messages
                    .contains("its deadline passed and the item was still open then"),
            "the wake says which item and why: {}",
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
    stop_schedule_host(&state).await;
}

/// The bound case: a wake the MCP host cannot deliver is not lost. A wait
/// whose waiter is a session this host holds no record of times out at its
/// deadline, the timer's run completes, and the waiter's wake stays owed in
/// the store under its key through the host's further delivery passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_the_mcp_host_cannot_deliver_stays_owed_under_its_key() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp, WaitingLlmClient::new(chrono::Duration::seconds(1))).await;
    let item_id = open_item(&state).await;
    let nobody = meerkat_core::SessionId::new();
    // The host's own write, as an agent's tool reaches the service: a
    // caller of the server has no such door.
    let receipt = meerkat::handle_unscoped_workgraph_tools_call(
        &state.workgraph_service,
        WAIT,
        &json!({
            "id": item_id,
            "until": "closed",
            "deadline_at": (chrono::Utc::now() + SETUP_DEADLINE).to_rfc3339(),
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
    let opened: meerkat::WorkWait =
        serde_json::from_value(receipt["wait"].clone()).expect("the receipt's wait");
    let driver = driver_at_wait_deadline(&state, &opened, &timer).await;
    let first = complete_timer_occurrence(&state, &driver, &timer).await;
    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    let owed = waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes;
    assert_eq!(
        owed.len(),
        1,
        "the timed-out wait owes its waiter one wake: {owed:?}"
    );
    let key = owed[0].wake.wake_key.clone();
    // A second completed occurrence proves another delivery pass happened.
    // The undelivered wake must stay owed under the same key.
    let second = complete_timer_occurrence(&state, &driver, &timer).await;
    assert_ne!(first.occurrence_id, second.occurrence_id);
    let later = waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes;
    assert_eq!(later.len(), 1, "nothing is lost: {later:?}");
    assert_eq!(later[0].wake.wake_key, key, "the same wake under its key");
    driver
        .release_executor_lease()
        .await
        .expect("release the fixture's firing lease");
}

/// A waiter that is durably gone: a session of the host's own agent opens a
/// wait and is archived through `meerkat_archive` before the wait's
/// deadline. Its wake can never be delivered, and the MCP host states that
/// fact: at the deadline the wake ends as undeliverable, once. It does not
/// stay owed to be delivered again for ever, and the archived session gets
/// no turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wake_of_a_waiter_archived_before_the_deadline_ends_on_the_mcp_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let scripted = WaitingLlmClient::new(SETUP_DEADLINE);
    let state = host_state(&temp, scripted.clone()).await;
    let item_id = open_item(&state).await;
    scripted.wait_for(&item_id);

    let ran = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        handle_tools_call(
            &state,
            "meerkat_run",
            &json!({
                "prompt": "Wait for the item.",
                "model": "claude-sonnet-4-5",
                "provider": "anthropic",
                "enable_workgraph": true,
            }),
        ),
    )
    .await
    .expect("meerkat_run answers")
    .expect("meerkat_run succeeds");
    let ran: Value = match ran["content"][0]["text"].as_str() {
        Some(text) => serde_json::from_str(text).expect("the run's payload"),
        None => ran,
    };
    let session_id = ran["session_id"]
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
    let timer = meerkat::ScheduleId::parse(
        receipt["timer_schedule_id"]
            .as_str()
            .expect("the receipt names the timer schedule"),
    )
    .expect("timer id");

    handle_tools_call(
        &state,
        "meerkat_archive",
        &json!({ "session_id": session_id }),
    )
    .await
    .expect("the session is archived");
    assert!(matches!(
        super::wake_session_standing_once(
            &state,
            &meerkat::SessionId::parse(&session_id).expect("session id"),
        )
        .await
        .expect("the host observes the durable archive"),
        meerkat::surface::WakeSessionStanding::Ended { .. }
    ));
    assert!(
        chrono::Utc::now() < opened.deadline_at,
        "the session was archived before the wait's deadline"
    );
    let driver = driver_at_wait_deadline(&state, &opened, &timer).await;
    complete_timer_occurrence(&state, &driver, &timer).await;

    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    let waiter_wake = || async {
        waits
            .wait(&opened.realm_id, &opened.namespace, &opened.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored")
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter)
    };
    let wake = waiter_wake().await;
    let owed = waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes;
    eprintln!(
        "an archived waiter on the MCP host: waiter_wake={wake:?} still_owed={:?} wake_turns={}",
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
    driver
        .release_executor_lease()
        .await
        .expect("release the fixture's firing lease");
}

/// Ask `meerkat_help` a question on `state`; returns the help session it
/// made.
async fn help_session_on(state: &MeerkatMcpState) -> meerkat_core::SessionId {
    let answer = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        handle_tools_call(
            state,
            "meerkat_help",
            &json!({
                "question": "How do I add an MCP server?",
                "model": "claude-sonnet-4-5",
                "provider": "anthropic",
            }),
        ),
    )
    .await
    .expect("meerkat_help answers")
    .expect("meerkat_help succeeds");
    let payload: Value = match answer["content"][0]["text"].as_str() {
        Some(text) => serde_json::from_str(text).expect("the help answer as JSON"),
        None => answer,
    };
    meerkat_core::SessionId::parse(
        payload["session_id"]
            .as_str()
            .expect("the help session's id"),
    )
    .expect("a session id")
}

/// Open a wait on `item_id` for `waiter` that times out `deadline_in_ms`
/// from now, as an agent's tool reaches the service; returns the wait and
/// its timer schedule.
async fn wait_for_session(
    state: &MeerkatMcpState,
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
async fn stored_wait(state: &MeerkatMcpState, opened: &meerkat::WorkWait) -> meerkat::WorkWait {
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
    state: &MeerkatMcpState,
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

/// A help session's tools exist only in the live session `meerkat_help`
/// built. While the server holds that session live, the wake of a wait it
/// waits on is delivered to it as a turn, like any session's. A restarted
/// server holds the help session only as a stored record, never delivers a
/// wake to it, and states so: at the deadline the session gets no turn, the
/// waiter's wake stays owed, and the wait's carrier is armed for the
/// deadline plus the age at which such a wake ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_help_sessions_wake_is_delivered_live_and_stays_owed_and_ages_cold_on_the_mcp_host() {
    let temp = tempfile::tempdir().expect("tempdir");

    // Live: the server that made the help session delivers its wake.
    let live_model = WaitingLlmClient::new(chrono::Duration::zero());
    let state = host_state(&temp, live_model.clone()).await;
    let help_session = help_session_on(&state).await;
    let live_item = open_item(&state).await;
    let (live_wait, _) = wait_for_session(&state, &live_item, &help_session, 300).await;
    for _ in 0..1500 {
        if live_model.wake_turns() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        live_model.wake_turns(),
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
    stop_schedule_host(&state).await;
    drop(state);

    // Cold: a restarted server over the same realm holds the help session
    // as a stored record.
    let cold_model = WaitingLlmClient::new(chrono::Duration::zero());
    let state = host_state(&temp, cold_model.clone()).await;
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
        "a cold help session on the MCP host: waiter_wake={wake:?} carrier={:?} carrier_due={due:?} deadline={}",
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
    assert!(
        cold_model.seen(|seen| seen.is_empty()),
        "the stored help session gets no turn"
    );
    stop_schedule_host(&state).await;
}

/// Hold the real host's arm answer without changing its request or outcome.
/// `open_wait_with_timer` cannot insert its wait until this answer is returned.
struct HoldRealWaitTimerBeforeInsert {
    inner: Arc<dyn meerkat::WorkWaitTimer>,
    armed: tokio::sync::Notify,
    release: tokio::sync::Notify,
    seen: std::sync::Mutex<Option<(meerkat::WorkWaitTimerRequest, String)>>,
}

#[async_trait::async_trait]
impl meerkat::WorkWaitTimer for HoldRealWaitTimerBeforeInsert {
    async fn arm(
        &self,
        request: &meerkat::WorkWaitTimerRequest,
    ) -> Result<meerkat::WorkWaitTimerArmed, meerkat::WorkWaitTimerError> {
        let armed = self.inner.arm(request).await?;
        *self.seen.lock().expect("arm observation") =
            Some((request.clone(), armed.timer_schedule_id.clone()));
        self.armed.notify_one();
        self.release.notified().await;
        Ok(armed)
    }

    fn wakes_may_be_owed(&self) {
        self.inner.wakes_may_be_owed();
    }
}

/// A wait the tool admitted does not lose its deadline when its real timer
/// runs before the wait is recorded. The host's own timer is armed, and its
/// answer is held until the timer's occurrence has completed with no wait
/// stored; the open then records the wait and observes it at once, so the
/// waiter's wake is owed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_mcp_wait_still_owes_its_wake_when_the_real_timer_completed_before_insert() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = host_state(&temp, WaitingLlmClient::new(chrono::Duration::seconds(1))).await;
    state
        .start_schedule_host()
        .expect("start the real MCP schedule host");
    let item = open_item(&state).await;
    let service = state.workgraph_service.clone();
    let slot = service.wait_timer_slot().expect("host timer slot").clone();
    let real_timer = slot.installed().expect("the host's real timer");
    let gate = Arc::new(HoldRealWaitTimerBeforeInsert {
        inner: Arc::clone(&real_timer),
        armed: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        seen: std::sync::Mutex::new(None),
    });
    slot.install(gate.clone());
    let nobody = meerkat_core::SessionId::new();
    // Start the 300 ms window when the task runs. If admission or arming
    // fails, the task returns without ever notifying the gate.
    let mut opening = tokio::spawn(async move {
        let deadline = chrono::Utc::now() + chrono::Duration::milliseconds(300);
        let arguments = json!({
            "id": item,
            "until": "closed",
            "deadline_at": deadline.to_rfc3339(),
            "waiter": { "kind": "session", "session_id": nobody.to_string() },
        });
        let result =
            meerkat::handle_unscoped_workgraph_tools_call(&service, WAIT, &arguments).await;
        (deadline, result)
    });
    tokio::select! {
        () = gate.armed.notified() => {}
        result = &mut opening => panic!("wait returned before the arm gate: {result:?}"),
    }
    let (requested, timer_id) = gate
        .seen
        .lock()
        .expect("arm observation")
        .clone()
        .expect("the real timer returned an id");
    // The observer can resume after the deadline. Use the store's
    // admission time and the real occurrence to prove the ordering.
    let due = requested.due_at();
    let timer = meerkat::ScheduleId::parse(&timer_id).expect("real timer id");
    let waits = meerkat::WorkWaitHost::new(Arc::clone(state.workgraph_service.store()));
    assert!(
        waits
            .wait(
                &requested.realm_id,
                &requested.namespace,
                &requested.wait_id
            )
            .await
            .expect("read before insert")
            .is_none(),
        "the gate holds before the durable wait exists"
    );
    let scheduled = state
        .schedule_service
        .get(&timer)
        .await
        .expect("the armed timer");
    assert_eq!(
        scheduled.trigger,
        meerkat::TriggerSpec::Once { due_at_utc: due }
    );
    assert!(
        matches!(
            &scheduled.target,
            meerkat::TargetBinding::HostRunnable(binding) if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE
        ),
        "the actual reserved wait handler is the target"
    );
    let mut completed = None;
    // The existing owed-wake row uses this same 1500 x 20ms hang guard.
    for _ in 0..1500 {
        completed = state
            .schedule_service
            .list_occurrences(&timer)
            .await
            .expect("the timer's actual occurrences")
            .into_iter()
            .find(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed);
        if completed.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let completed = completed.expect("the real timer handler completed while insert was held");
    assert_eq!(completed.due_at_utc, due);
    assert!(
        completed.completed_at_utc.is_some_and(|at| at >= due),
        "the real timer completed at or after its due time"
    );
    assert!(
        waits
            .wait(
                &requested.realm_id,
                &requested.namespace,
                &requested.wait_id
            )
            .await
            .expect("read after the timer completed")
            .is_none(),
        "the actual completed handler ran before the wait was stored"
    );
    assert!(
        !opening.is_finished(),
        "the open call still awaits the gate"
    );
    eprintln!(
        "HELD_INSERT timer_completed={} wait_absent=true observed_at={} deadline={}",
        serde_json::to_string(&completed).expect("occurrence receipt"),
        chrono::Utc::now(),
        requested.deadline_at
    );
    gate.release.notify_one();
    let (deadline, result) = opening.await.expect("the original open task returns");
    eprintln!("HELD_INSERT original_open_result={result:?}");
    let receipt =
        result.expect("the original eligible wait is admitted after the real arm returns");
    let opened: meerkat::WorkWait =
        serde_json::from_value(receipt["wait"].clone()).expect("actual wait receipt");
    assert_eq!(opened.wait_id, requested.wait_id);
    assert_eq!(opened.deadline_at, deadline);
    assert_eq!(
        receipt["timer_schedule_id"].as_str(),
        Some(timer_id.as_str())
    );
    assert!(
        opened.created_at < deadline,
        "the store admitted the wait with a future deadline"
    );
    assert_eq!(requested.deadline_at, deadline, "no deadline was changed");
    assert_eq!(
        opened.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter),
        meerkat::WorkWaitWakeState::Owed,
        "the open itself owes the wake before any later delivery pass"
    );
    slot.install(real_timer);
    let mut stored = stored_wait(&state, &opened).await;
    for _ in 0..1500 {
        if stored.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter)
            != meerkat::WorkWaitWakeState::NotOwed
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        stored = stored_wait(&state, &opened).await;
    }
    let actual_wake = stored.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    let timer_after = state.schedule_service.get(&timer).await;
    let occurrences_after = state.schedule_service.list_occurrences(&timer).await;
    eprintln!(
        "HELD_INSERT final_wait={} wake={actual_wake:?} timer_after={timer_after:?} occurrences_after={occurrences_after:?}",
        serde_json::to_string(&stored).expect("stored wait receipt")
    );
    stop_schedule_host(&state).await;
    assert_eq!(
        actual_wake,
        meerkat::WorkWaitWakeState::Owed,
        "an admitted wait must owe its wake after its real deadline even when the original timer completed before insert"
    );
}
