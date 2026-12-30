//! `workgraph_wait` on the RPC host: the host's schedule host lends the wait
//! timer while it runs, keeps the wait runnable for itself at the typed
//! schedule doors, and a wait an agent opened ends at its deadline as one
//! turn of that agent's session.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat::surface::WORKGRAPH_WAIT_RUNNABLE;
use serde_json::{Value, json};

use super::*;
use crate::handlers::schedule::{handle_create, handle_update};
use crate::protocol::RpcId;

const WAIT: &str = "workgraph_wait";

/// The RPC runtime `rkat-rpc` composes over a realm's own stores, with the
/// realm's identity set as its startup sets it.
async fn realm_runtime(temp: &tempfile::TempDir, realm: &str) -> Arc<SessionRuntime> {
    let (_, bundle) = meerkat::open_realm_persistence_in(
        temp.path(),
        realm,
        Some(meerkat_store::RealmBackend::Sqlite),
        None,
    )
    .await
    .expect("realm persistence");
    let runtime = Arc::new(
        SessionRuntime::new(
            meerkat::AgentFactory::new(temp.path().join("sessions"))
                .builtins(true)
                .shell(true)
                .schedule(true)
                .memory(true),
            meerkat_core::Config::default(),
            1,
            bundle,
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime"),
    );
    runtime.set_realm_context(
        Some(meerkat_core::connection::RealmId::parse(realm).expect("realm id")),
        None,
        None,
    );
    runtime
}

/// Whether the tools offered over the runtime's WorkGraph service now hold
/// the wait.
fn wait_is_offered(runtime: &SessionRuntime) -> bool {
    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    meerkat::offered_workgraph_tools_list(&service)
        .iter()
        .any(|tool| tool["name"] == WAIT)
}

fn raw(value: Value) -> Box<serde_json::value::RawValue> {
    serde_json::value::RawValue::from_string(value.to_string()).expect("raw params")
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

/// The RPC host lends the wait timer for exactly as long as its schedule
/// host runs: the tools offered over its WorkGraph service hold
/// `workgraph_wait` once the schedule host started, not before, and not
/// after it stopped.
#[tokio::test]
async fn the_rpc_host_offers_the_wait_only_while_its_schedule_host_runs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-wait-offer").await;
    assert!(
        !wait_is_offered(&runtime),
        "no schedule host runs yet: nothing fires a deadline"
    );

    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    assert!(
        wait_is_offered(&runtime),
        "the running schedule host lends the wait timer"
    );

    runtime.shutdown_schedule_host().await;
    assert!(
        !wait_is_offered(&runtime),
        "a stopped schedule host has taken its timer back"
    );
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// The typed schedule doors ask the host's list: `schedule/create` and an
/// `schedule/update` that retargets refuse, as invalid params and by name,
/// a host runnable the host reserved in its schedule service, whichever
/// name it is. Nothing is stored, and a name the host did not reserve is
/// taken as before.
#[tokio::test]
async fn the_typed_schedule_doors_refuse_a_host_runnable_the_host_reserved() {
    const KEPT: &str = "host.kept.v1";
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-reserved-runnable-door").await;
    runtime
        .schedule_service()
        .reserve_host_runnable(meerkat::HostRunnableName::parse(KEPT).expect("runnable name"));

    let params = raw(create_on(KEPT));
    let response = handle_create(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await;
    let refusal = response.error.expect("the create is refused");
    assert_eq!(refusal.code, crate::error::INVALID_PARAMS, "{refusal:?}");
    assert!(refusal.message.contains(KEPT), "{refusal:?}");
    assert!(
        runtime
            .schedule_service()
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "nothing is stored"
    );

    let params = raw(create_on("host.other.v1"));
    let response = handle_create(Some(RpcId::Num(2)), Some(params.as_ref()), runtime.clone()).await;
    assert!(
        response.error.is_none(),
        "a runnable the host did not reserve is taken as before: {:?}",
        response.error
    );
    let stored = runtime
        .schedule_service()
        .list()
        .await
        .expect("list schedules");
    assert_eq!(stored.len(), 1, "{stored:?}");

    let params = raw(json!({
        "schedule_id": stored[0].schedule_id.to_string(),
        "target": { "target_kind": "host_runnable", "runnable": KEPT },
    }));
    let response = handle_update(Some(RpcId::Num(3)), Some(params.as_ref()), runtime.clone()).await;
    let refusal = response.error.expect("the retargeting update is refused");
    assert_eq!(refusal.code, crate::error::INVALID_PARAMS, "{refusal:?}");
    assert!(refusal.message.contains(KEPT), "{refusal:?}");
    let after = runtime
        .schedule_service()
        .get(&stored[0].schedule_id)
        .await
        .expect("stored schedule");
    assert_eq!(
        serde_json::to_value(&after.target).expect("target"),
        serde_json::to_value(&stored[0].target).expect("target"),
        "a refused update changes nothing"
    );
    assert_eq!(after.revision, stored[0].revision);
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// `schedule/create` and `schedule/update` refuse the wait runnable as
/// invalid params, naming it: a create stores nothing and an update that
/// retargets a schedule to it leaves the schedule as it was. Another host
/// runnable is taken as before, and so is an update that names no target.
/// The name is on the host's list because the RPC host serves waits.
#[tokio::test]
async fn schedule_create_and_update_refuse_the_wait_runnable_on_the_rpc_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-wait-runnable-door").await;
    let assert_refused = |response: crate::protocol::RpcResponse| {
        let refusal = response.error.expect("the request is refused");
        assert_eq!(refusal.code, crate::error::INVALID_PARAMS, "{refusal:?}");
        assert!(
            refusal.message.contains(WORKGRAPH_WAIT_RUNNABLE),
            "{refusal:?}"
        );
    };

    let params = raw(create_on(WORKGRAPH_WAIT_RUNNABLE));
    let response = handle_create(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await;
    assert_refused(response);
    assert!(
        runtime
            .schedule_service()
            .list()
            .await
            .expect("list schedules")
            .is_empty(),
        "nothing is stored"
    );

    let params = raw(create_on("host.other.v1"));
    let response = handle_create(Some(RpcId::Num(2)), Some(params.as_ref()), runtime.clone()).await;
    assert!(
        response.error.is_none(),
        "a runnable the host did not reserve is taken as before: {:?}",
        response.error
    );
    let stored = runtime
        .schedule_service()
        .list()
        .await
        .expect("list schedules");
    assert_eq!(stored.len(), 1, "{stored:?}");
    let before = serde_json::to_value(&stored[0].target).expect("target");

    let params = raw(json!({
        "schedule_id": stored[0].schedule_id.to_string(),
        "target": { "target_kind": "host_runnable", "runnable": WORKGRAPH_WAIT_RUNNABLE },
    }));
    let response = handle_update(Some(RpcId::Num(3)), Some(params.as_ref()), runtime.clone()).await;
    assert_refused(response);
    let after = runtime
        .schedule_service()
        .get(&stored[0].schedule_id)
        .await
        .expect("stored schedule");
    assert_eq!(
        serde_json::to_value(&after.target).expect("target"),
        before,
        "a refused update changes nothing"
    );
    assert_eq!(after.revision, stored[0].revision);

    let params = raw(json!({
        "schedule_id": stored[0].schedule_id.to_string(),
        "name": "renamed",
    }));
    let response = handle_update(Some(RpcId::Num(4)), Some(params.as_ref()), runtime.clone()).await;
    assert!(
        response.error.is_none(),
        "an update that names no target is taken as before: {:?}",
        response.error
    );
    runtime.try_shutdown().await.expect("the runtime stops");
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

/// On the RPC host with the factory `rkat-rpc` builds, through the runtime
/// a `session/create` and a `turn/start` reach: a session with the
/// WorkGraph tools on is offered `workgraph_wait` while the host's schedule
/// host runs, its model's call opens a wait on an open item and arms the
/// timer, and when the deadline passes the session gets exactly one further
/// turn, whose prompt says which item and why. Nothing stays owed and no
/// second turn follows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_an_agent_opened_ends_at_its_deadline_as_exactly_one_turn_on_the_rpc_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-wait-end-to-end").await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");

    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({ "title": "an item that stays open" }),
    )
    .await
    .expect("the item is created");
    let item_id = created["item"]["id"]
        .as_str()
        .expect("the item's id")
        .to_string();

    let scripted = Arc::new(WaitingLlmClient {
        item_id: item_id.clone(),
        deadline_in: chrono::Duration::milliseconds(1500),
        calls: AtomicUsize::new(0),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
    runtime.set_default_llm_client(Some(Arc::clone(&client)));
    let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client);
    build.override_workgraph = meerkat_core::ToolCategoryOverride::Enable;
    let id = runtime
        .create_session(build, None, None, Vec::new())
        .await
        .expect("the session is created");
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
    runtime
        .start_turn_via_runtime(
            &id,
            "Wait for the item.".to_string().into(),
            Vec::new(),
            event_tx,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("the session's turn ends");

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
    let waits = meerkat::WorkWaitHost::new(runtime.workgraph_store());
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
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// The bound case: a wake the RPC host cannot deliver is not lost. A wait
/// whose waiter is a session this host holds no record of times out at its
/// deadline, the timer's run completes, and the waiter's wake stays owed in
/// the store under its key through the host's further delivery passes. No
/// session of the host gets a turn for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_the_rpc_host_cannot_deliver_stays_owed_under_its_key() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-wait-undelivered").await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({ "title": "an item that stays open" }),
    )
    .await
    .expect("the item is created");
    let nobody = meerkat_core::SessionId::new();
    let receipt = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        WAIT,
        &json!({
            "id": created["item"]["id"],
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

    let waits = meerkat::WorkWaitHost::new(runtime.workgraph_store());
    let mut owed = Vec::new();
    for _ in 0..1500 {
        owed = waits
            .owed_wakes(None, 10)
            .await
            .expect("the owed wakes")
            .wakes;
        let completed = runtime
            .schedule_service()
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed);
        if !owed.is_empty() && completed {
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
        runtime
            .schedule_service()
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed),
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
    assert!(
        runtime
            .session_state(&nobody)
            .await
            .expect("the session's state")
            .is_none(),
        "no session was made for the wake"
    );
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// A waiter that is durably gone: a session opens a wait and is archived, as
/// `session/archive` archives it, before the wait's deadline. Its wake can
/// never be delivered, and the RPC host states that fact: at the deadline
/// the wake ends as undeliverable, once. It does not stay owed to be
/// delivered again for ever, and the archived session gets no turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wake_of_a_waiter_archived_before_the_deadline_ends_on_the_rpc_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-wait-archived-waiter").await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");

    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({ "title": "an item that stays open" }),
    )
    .await
    .expect("the item is created");
    let item_id = created["item"]["id"]
        .as_str()
        .expect("the item's id")
        .to_string();

    let scripted = Arc::new(WaitingLlmClient {
        item_id: item_id.clone(),
        deadline_in: chrono::Duration::seconds(4),
        calls: AtomicUsize::new(0),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let client: Arc<dyn meerkat_client::LlmClient> = scripted.clone();
    runtime.set_default_llm_client(Some(Arc::clone(&client)));
    let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(client);
    build.override_workgraph = meerkat_core::ToolCategoryOverride::Enable;
    let id = runtime
        .create_session(build, None, None, Vec::new())
        .await
        .expect("the session is created");
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
    runtime
        .start_turn_via_runtime(
            &id,
            "Wait for the item.".to_string().into(),
            Vec::new(),
            event_tx,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("the session's turn ends");
    let receipt: Value = serde_json::from_str(
        &scripted
            .seen(|seen| seen.get(1).and_then(|request| request.tool_answer.clone()))
            .expect("the call is answered a receipt"),
    )
    .expect("the receipt");
    let opened: meerkat::WorkWait =
        serde_json::from_value(receipt["wait"].clone()).expect("the receipt's wait");

    runtime
        .archive_session(&id)
        .await
        .expect("the session is archived");
    assert!(
        chrono::Utc::now() < opened.deadline_at,
        "the session was archived before the wait's deadline"
    );

    let waits = meerkat::WorkWaitHost::new(runtime.workgraph_store());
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
        "an archived waiter on the RPC host: waiter_wake={wake:?} still_owed={:?} wake_turns={}",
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
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// Ask `help/ask` a question on `runtime`; returns the help session it made.
async fn help_session_on(runtime: &Arc<SessionRuntime>) -> meerkat_core::SessionId {
    let params = raw(json!({
        "question": "How do I add an MCP server?",
        "model": "claude-sonnet-4-5",
        "provider": "anthropic",
    }));
    let response = crate::handlers::help::handle_ask(
        None,
        Some(&params),
        Arc::clone(runtime),
        &crate::router::NotificationSink::noop(),
        &runtime.runtime_adapter(),
        None,
    )
    .await;
    assert!(response.error.is_none(), "help/ask failed: {response:?}");
    let result: Value =
        serde_json::from_str(response.result.as_ref().expect("the help result").get())
            .expect("the help result as JSON");
    meerkat_core::SessionId::parse(
        result["session_id"]
            .as_str()
            .expect("the help session's id"),
    )
    .expect("a session id")
}

/// A model that answers text to every request and keeps what each held, for
/// a session that waits on `item_id`.
fn answering_client(item_id: &str) -> Arc<WaitingLlmClient> {
    Arc::new(WaitingLlmClient {
        item_id: item_id.to_string(),
        deadline_in: chrono::Duration::zero(),
        // Past its first request, the one that would open a wait.
        calls: AtomicUsize::new(1),
        seen: std::sync::Mutex::new(Vec::new()),
    })
}

/// An open item of the realm; returns its id.
async fn open_item(runtime: &SessionRuntime) -> String {
    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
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

/// Open a wait on `item_id` for `waiter` that times out `deadline_in_ms`
/// from now; returns the wait and its timer schedule.
async fn wait_for_session(
    runtime: &SessionRuntime,
    item_id: &str,
    waiter: &meerkat_core::SessionId,
    deadline_in_ms: i64,
) -> (meerkat::WorkWait, meerkat::ScheduleId) {
    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let receipt = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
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
async fn stored_wait(runtime: &SessionRuntime, opened: &meerkat::WorkWait) -> meerkat::WorkWait {
    meerkat::WorkWaitHost::new(runtime.workgraph_store())
        .wait(&opened.realm_id, &opened.namespace, &opened.wait_id)
        .await
        .expect("read the wait")
        .expect("the wait is stored")
}

/// When the pending occurrence of the carrier the host armed for `wait` is
/// due, read with the host's own authority; `None` when the wait names no
/// carrier or its carrier has no pending occurrence.
async fn carrier_due(
    runtime: &SessionRuntime,
    wait: &meerkat::WorkWait,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let carrier = meerkat::ScheduleId::parse(wait.wake_carrier_schedule_id.as_deref()?).ok()?;
    runtime
        .schedule_service()
        .list_occurrences(&carrier)
        .await
        .expect("the carrier's occurrences")
        .into_iter()
        .filter(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Pending)
        .map(|occurrence| occurrence.due_at_utc)
        .max()
}

/// A help session's tools exist only in the process that made it. While
/// that process holds the session live, the wake of a wait it waits on is
/// delivered to it as a turn, like any session's. A host that holds the
/// help session only as a stored record never delivers a wake to it, and
/// states so: at the deadline the session gets no turn, the waiter's wake
/// stays owed (it is not recorded delivered), and the wait's carrier is
/// armed for the deadline plus the age at which such a wake ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_help_sessions_wake_is_delivered_live_and_stays_owed_and_ages_cold_on_the_rpc_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let realm = "rpc-wait-help-waiter";

    // Live: the runtime that made the help session delivers its wake.
    let runtime = realm_runtime(&temp, realm).await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let live_item = open_item(&runtime).await;
    let live_model = answering_client(&live_item);
    runtime.set_default_llm_client(Some(
        live_model.clone() as Arc<dyn meerkat_client::LlmClient>
    ));
    let help_session = help_session_on(&runtime).await;
    let (live_wait, _) = wait_for_session(&runtime, &live_item, &help_session, 300).await;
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
    let mut live_wake = stored_wait(&runtime, &live_wait)
        .await
        .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    for _ in 0..500 {
        if live_wake == meerkat::WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        live_wake = stored_wait(&runtime, &live_wait)
            .await
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    }
    assert_eq!(
        live_wake,
        meerkat::WorkWaitWakeState::Delivered,
        "the wake of a live help session is delivered"
    );
    runtime
        .try_shutdown()
        .await
        .expect("the first runtime stops");
    drop(runtime);

    // Cold: a restarted host holds the help session as a stored record.
    let runtime = realm_runtime(&temp, realm).await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let cold_item = open_item(&runtime).await;
    let cold_model = answering_client(&cold_item);
    runtime.set_default_llm_client(Some(
        cold_model.clone() as Arc<dyn meerkat_client::LlmClient>
    ));
    let (cold_wait, timer) = wait_for_session(&runtime, &cold_item, &help_session, 300).await;
    for _ in 0..1500 {
        let completed = runtime
            .schedule_service()
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed);
        let wake = stored_wait(&runtime, &cold_wait)
            .await
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
        if completed && wake != meerkat::WorkWaitWakeState::NotOwed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The host's further delivery passes.
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let wait = stored_wait(&runtime, &cold_wait).await;
    let wake = wait.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    let due = carrier_due(&runtime, &wait).await;
    eprintln!(
        "a cold help session on the RPC host: waiter_wake={wake:?} carrier={:?} carrier_due={due:?} deadline={}",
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
    runtime.try_shutdown().await.expect("the runtime stops");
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
/// at the typed schedule doors. `schedule/list` leaves it out.
/// `schedule/get`, `schedule/update`, `schedule/pause`, `schedule/resume`
/// and `schedule/delete` answer exactly as for an id that names nothing and
/// leave the schedule as it was; `schedule/occurrences` answers what it
/// answers for such an id. `schedule/create` on the carrier's runnable is
/// refused by name. The host's own delete, through its service, works.
///
/// What a door logs says no more than its answer: the log lines that name
/// the schedule's id are the same for the host's own schedule as for an id
/// that names nothing, once the id is replaced on both sides, or there is
/// none in both.
#[tokio::test]
async fn the_typed_schedule_doors_keep_the_hosts_own_schedules_from_a_caller() {
    use crate::handlers::schedule::{
        handle_delete, handle_get, handle_list, handle_occurrences, handle_pause, handle_resume,
    };
    use meerkat::surface::WORKGRAPH_WAIT_CARRIER_RUNNABLE;

    let (log, _anchor, _capture) = CapturedLog::start();
    tracing::debug!("the capture reads this thread's log");
    assert_eq!(
        log.take_lines_naming("the capture reads").len(),
        1,
        "the row captures what its thread logs"
    );
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-host-owned-door").await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let service = runtime.schedule_service();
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
    let params = raw(create_on("host.other.v1"));
    let response = handle_create(Some(RpcId::Num(1)), Some(params.as_ref()), runtime.clone()).await;
    assert!(response.error.is_none(), "{:?}", response.error);
    let unknown = meerkat::ScheduleId::new();
    let answer = |response: crate::protocol::RpcResponse| {
        serde_json::to_value(&response).expect("the response as JSON")
    };
    let id_only =
        |schedule_id: &meerkat::ScheduleId| json!({ "schedule_id": schedule_id.to_string() });
    let rename = |schedule_id: &meerkat::ScheduleId| json!({ "schedule_id": schedule_id.to_string(), "name": "renamed by a caller" });

    let listed = answer(handle_list(Some(RpcId::Num(2)), None, runtime.clone()).await);
    let listed_text = listed.to_string();
    assert!(
        !listed_text.contains(&own.schedule_id.to_string())
            && !listed_text.contains(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
        "the host's own schedule is not listed: {listed}"
    );
    assert!(
        listed_text.contains("host.other.v1"),
        "a caller's schedule is listed: {listed}"
    );

    let mut differing: Vec<String> = Vec::new();
    macro_rules! at_the_door {
        ($door:literal, $handler:path, $params:expr) => {{
            let own_params = raw($params(&own.schedule_id));
            let unknown_params = raw($params(&unknown));
            log.clear();
            let of_own = answer(
                $handler(Some(RpcId::Num(9)), Some(own_params.as_ref()), runtime.clone()).await,
            );
            let own_log = log.take_lines_naming(&own.schedule_id.to_string());
            let of_unknown = answer(
                $handler(Some(RpcId::Num(9)), Some(unknown_params.as_ref()), runtime.clone())
                    .await,
            );
            let unknown_log = log.take_lines_naming(&unknown.to_string());
            if of_own != of_unknown {
                differing.push(format!(
                    "{}: the host's own schedule answers {of_own}, an id that names nothing {of_unknown}",
                    $door
                ));
            }
            if own_log != unknown_log {
                differing.push(format!(
                    "{}: the log names the host's own schedule in {own_log:#?}, an id that names nothing in {unknown_log:#?}",
                    $door
                ));
            }
            of_unknown
        }};
    }
    for refusal in [
        at_the_door!("schedule/get", handle_get, id_only),
        at_the_door!("schedule/update", handle_update, rename),
        at_the_door!("schedule/pause", handle_pause, id_only),
        at_the_door!("schedule/resume", handle_resume, id_only),
        at_the_door!("schedule/delete", handle_delete, id_only),
    ] {
        assert_eq!(
            refusal["error"]["code"],
            json!(crate::error::SCHEDULE_NOT_FOUND),
            "an id that names nothing is not found: {refusal}"
        );
    }
    at_the_door!("schedule/occurrences", handle_occurrences, id_only);
    let after = service
        .get(&own.schedule_id)
        .await
        .expect("the host reads its own schedule");
    eprintln!(
        "the host's own schedule at the RPC doors: differing={differing:#?} revision {:?} -> {:?} phase {:?}",
        own.revision, after.revision, after.phase
    );
    assert!(differing.is_empty(), "{differing:#?}");
    assert_eq!(after.revision, own.revision, "no door changed the schedule");
    assert_eq!(after.phase, own.phase, "no door paused or deleted it");

    let params = raw(create_on(WORKGRAPH_WAIT_CARRIER_RUNNABLE));
    let response = handle_create(Some(RpcId::Num(3)), Some(params.as_ref()), runtime.clone()).await;
    let refusal = response
        .error
        .expect("a caller's create on the carrier's runnable is refused");
    assert_eq!(refusal.code, crate::error::INVALID_PARAMS, "{refusal:?}");
    assert!(
        refusal.message.contains(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
        "{refusal:?}"
    );

    service
        .delete(&own.schedule_id)
        .await
        .expect("the host deletes its own schedule");
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// One `workgraph/waits` request through the router, answered as its result
/// or as its refusal's code and message.
async fn waits_read(
    router: &crate::router::MethodRouter,
    params: Option<Value>,
) -> Result<Value, (i32, String)> {
    let response = router
        .dispatch(crate::protocol::RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(7)),
            method: "workgraph/waits".to_string(),
            params: params.map(raw),
        })
        .await
        .expect("a request with an id is answered");
    assert_eq!(response.id, Some(RpcId::Num(7)), "answered under its id");
    match response.error {
        Some(refusal) => Err((refusal.code, refusal.message)),
        None => Ok(
            serde_json::from_str(response.result.expect("a result or an error").get())
                .expect("result json"),
        ),
    }
}

/// `workgraph/waits` reads, through the router, how the waits of the realm
/// and their wakes stand: the same rows the tool `workgraph_wait_status`
/// shows. With no params it lists the waits that are waiting or owe a wake,
/// newest first. `waiter` keeps the waits of one waiter, `wait_id` reads one
/// wait. A row holds the wait's own facts and nothing else: no waiter, no
/// realm, no text of the item. A wait id that names nothing is refused as
/// invalid params, and so, in the same words, is a wait asked for under
/// another waiter.
#[tokio::test]
async fn workgraph_waits_reads_how_the_realms_waits_stand_through_the_router() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-waits-read").await;
    let service = runtime
        .workgraph_service()
        .expect("the realm's WorkGraph service");
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({ "title": "an item with a title no row repeats" }),
    )
    .await
    .expect("the item is created");
    let first = meerkat_core::SessionId::new();
    let second = meerkat_core::SessionId::new();
    let mut opened = Vec::new();
    for waiter in [&first, &second] {
        let request: meerkat::OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": created["item"]["id"],
            "until": "closed",
            "deadline_at": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
            "waiter": { "kind": "session", "session_id": waiter.to_string() },
        }))
        .expect("wait request");
        opened.push(service.open_wait(request).await.expect("open the wait"));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let id_of = |index: usize| json!(opened[index].wait_id);

    let config_store: Arc<dyn meerkat_core::ConfigStore> =
        Arc::new(meerkat_core::MemoryConfigStore::new(
            meerkat_core::Config::default(),
            meerkat_models::canonical(),
        ));
    let router = crate::router::MethodRouter::new(
        Arc::clone(&runtime),
        config_store,
        crate::router::NotificationSink::noop(),
    )
    .expect("the router over the runtime");

    let all = waits_read(&router, None)
        .await
        .expect("the read with no params is answered");
    let rows = all["waits"].as_array().expect("the waits of the answer");
    assert_eq!(rows.len(), 2, "both waits of the realm: {all}");
    assert_eq!(rows[0]["wait_id"], id_of(1), "newest first: {all}");
    assert_eq!(rows[1]["wait_id"], id_of(0), "newest first: {all}");
    assert_eq!(all["truncated"], json!(false), "{all}");
    for row in rows {
        let mut keys: Vec<&str> = row
            .as_object()
            .expect("a row is an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "created_at",
                "deadline_at",
                "item_id",
                "owner_wake",
                "state",
                "until",
                "wait_id",
                "waiter_wake",
            ],
            "a row holds the wait's own facts and nothing else: {row}"
        );
        assert_eq!(row["state"], json!("waiting"), "{row}");
        assert_eq!(row["waiter_wake"], json!("not_owed"), "{row}");
        assert_eq!(row["owner_wake"], json!("not_owed"), "{row}");
    }
    let text = all.to_string();
    assert!(
        !text.contains(&first.to_string())
            && !text.contains(&second.to_string())
            && !text.contains("no row repeats"),
        "no waiter and no text of the item: {text}"
    );

    let of_first = waits_read(
        &router,
        Some(json!({ "waiter": { "kind": "session", "session_id": first.to_string() } })),
    )
    .await
    .expect("the read of one waiter is answered");
    let rows = of_first["waits"].as_array().expect("the waits");
    assert_eq!(rows.len(), 1, "{of_first}");
    assert_eq!(rows[0]["wait_id"], id_of(0), "{of_first}");

    let one = waits_read(&router, Some(json!({ "wait_id": id_of(1) })))
        .await
        .expect("the read of one wait is answered");
    let rows = one["waits"].as_array().expect("the waits");
    assert_eq!(rows.len(), 1, "{one}");
    assert_eq!(rows[0]["wait_id"], id_of(1), "{one}");

    let unknown = "wait-that-names-nothing";
    let (unknown_code, unknown_words) = waits_read(&router, Some(json!({ "wait_id": unknown })))
        .await
        .expect_err("a wait id that names nothing is refused");
    assert_eq!(
        unknown_code,
        crate::error::INVALID_PARAMS,
        "{unknown_words}"
    );
    let own_id = opened[0].wait_id.to_string();
    let (other_code, other_words) = waits_read(
        &router,
        Some(json!({
            "wait_id": id_of(0),
            "waiter": { "kind": "session", "session_id": second.to_string() },
        })),
    )
    .await
    .expect_err("a wait asked for under another waiter is refused");
    assert_eq!(other_code, unknown_code, "{other_words}");
    assert_eq!(
        other_words.replace(&own_id, "ID"),
        unknown_words.replace(unknown, "ID"),
        "another waiter's wait is refused in the words of a wait that does not exist"
    );

    let (code, words) = waits_read(&router, Some(json!(42)))
        .await
        .expect_err("params the method cannot read are refused");
    assert_eq!(code, crate::error::INVALID_PARAMS, "{words}");
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// A stored session another runtime owner serves, on the RPC host: another
/// runtime on the realm holds the session's hosting claim. This host makes
/// no second live copy of the session, and that owner's host delivers the
/// wake itself. The standing holds no typed fact against the session (its
/// record is an ordinary one), so the delivery is asked, and it answers
/// that this host does not deliver the wake: the wait is told, the wake
/// stays owed, the session gets no turn here, and the wait's carrier is
/// armed for the deadline plus the age at which such a wake ends.
///
/// The readying that refuses it answers a caller of the RPC surface what
/// the hosting claim's typed refusal is answered as there: the same code,
/// message and data.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_a_stored_session_another_runtime_owner_serves_stays_owed_and_ages_on_the_rpc_host()
 {
    let temp = tempfile::tempdir().expect("tempdir");
    let realm = "rpc-wait-served-elsewhere";

    // An earlier host made the session, ran one turn of it and stopped.
    let earlier = realm_runtime(&temp, realm).await;
    let earlier_item = open_item(&earlier).await;
    let earlier_client: Arc<dyn meerkat_client::LlmClient> = answering_client(&earlier_item);
    earlier.set_default_llm_client(Some(Arc::clone(&earlier_client)));
    let mut build = meerkat::AgentBuildConfig::new("claude-sonnet-4-5");
    build.llm_client_override = Some(earlier_client);
    let session_id = earlier
        .create_session(build, None, None, Vec::new())
        .await
        .expect("the session is created");
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(100);
    earlier
        .start_turn_via_runtime(
            &session_id,
            "Say that you are here.".to_string().into(),
            Vec::new(),
            event_tx,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("the session's turn ends");
    earlier
        .try_shutdown()
        .await
        .expect("the earlier runtime stops");
    drop(earlier);

    // This host holds the session as a stored record, and another runtime
    // owner of the realm holds the session's hosting claim.
    let runtime = realm_runtime(&temp, realm).await;
    let _other_owners_claim = meerkat_runtime::SessionHostingAuthority::new(
        runtime
            .runtime_adapter()
            .hosting_authority()
            .capability()
            .clone(),
        meerkat_runtime::HostingOwner::mint(),
    )
    .grant(&session_id)
    .expect("another runtime owner takes the session's hosting claim");
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the schedule host");
    let item = open_item(&runtime).await;
    let model = answering_client(&item);
    runtime.set_default_llm_client(Some(model.clone() as Arc<dyn meerkat_client::LlmClient>));
    let (opened, timer) = wait_for_session(&runtime, &item, &session_id, 300).await;
    for _ in 0..1500 {
        let completed = runtime
            .schedule_service()
            .list_occurrences(&timer)
            .await
            .expect("the timer's occurrences")
            .iter()
            .any(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Completed);
        let wake = stored_wait(&runtime, &opened)
            .await
            .wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
        if completed && wake != meerkat::WorkWaitWakeState::NotOwed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The host's further delivery passes: read the wait until its carrier
    // is armed, for at most twenty seconds.
    let armed_by = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut wait = stored_wait(&runtime, &opened).await;
    let mut due = carrier_due(&runtime, &wait).await;
    while due.is_none() && tokio::time::Instant::now() < armed_by {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        wait = stored_wait(&runtime, &opened).await;
        due = carrier_due(&runtime, &wait).await;
    }
    let wake = wait.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    let age = chrono::Duration::from_std(meerkat::WORK_WAIT_OWNER_NOT_FOUND_AGE)
        .expect("the age fits a chrono duration");
    assert_eq!(
        (
            wake,
            due.is_some_and(|due| (due - (opened.deadline_at + age)).num_seconds().abs() <= 1),
            model.seen(|seen| seen.len()),
        ),
        (meerkat::WorkWaitWakeState::Owed, true, 0),
        "the wake, the wait's carrier armed for the deadline plus the age, turns the stored \
         session got: carrier {:?} due {due:?}, deadline {}",
        wait.wake_carrier_schedule_id,
        opened.deadline_at
    );

    let refused = runtime
        .ensure_runtime_executor(&session_id)
        .await
        .expect_err("the readying refuses a session another runtime owner serves");
    let typed = crate::session_runtime::session_error_to_rpc(
        meerkat_core::service::SessionError::ServedElsewhere {
            id: session_id.clone(),
        },
    );
    assert_eq!(
        (refused.code, &refused.message, &refused.data),
        (typed.code, &typed.message, &typed.data),
        "the readying answers the hosting claim's typed refusal as the RPC surface answers it"
    );
    runtime.try_shutdown().await.expect("the runtime stops");
}

/// What the RPC host answers a wake whose session is not ready, by the
/// typed class of the readying's refusal. The hosting claim's refusal of a
/// session another runtime owner serves is answered as a session this host
/// does not deliver the wake to. Every other refusal is answered as the
/// error it is, with the message the readying answers a caller of the RPC
/// surface: a stored session whose durable run is withheld from resume (the
/// wake stays owed and is asked again), and a refusal that is no session
/// error of the claim or the cold attach. A delivery of a fired occurrence
/// is answered that same error for every one of them, the session another
/// runtime owner serves included.
#[test]
fn the_rpc_host_answers_a_wake_by_the_typed_class_of_the_readyings_refusal() {
    use crate::session_runtime::{RuntimeExecutorUnready, session_error_to_rpc};
    use meerkat_core::service::SessionError;

    let session_id = meerkat_core::SessionId::new();
    let served_elsewhere = || SessionError::ServedElsewhere {
        id: session_id.clone(),
    };
    let held = || SessionError::DurableTailHeldForRecovery {
        id: session_id.clone(),
    };
    let not_found = || SessionError::NotFound {
        id: session_id.clone(),
    };
    let of_the_claim = |error: SessionError| RuntimeExecutorUnready::ColdAttach(Box::new(error));
    let in_words = |answer: Result<WakePromptDelivery, ScheduleDomainError>| match answer {
        Ok(WakePromptDelivery::NeverDeliveredHere { .. }) => "never delivered here".to_string(),
        Ok(_) => "another answer".to_string(),
        Err(ScheduleDomainError::Internal(message)) => format!("internal: {message}"),
        Err(_) => "another error".to_string(),
    };
    let the_wake = |unready: RuntimeExecutorUnready| {
        in_words(ScheduledSessionUnready::from_executor(unready).into_wake_answer(&session_id))
    };
    let the_fire = |unready: RuntimeExecutorUnready| {
        in_words(Err(
            ScheduledSessionUnready::from_executor(unready).into_error()
        ))
    };
    let as_the_rpc_surface_answers =
        |error: SessionError| format!("internal: {}", session_error_to_rpc(error).message);

    assert_eq!(
        [
            the_wake(of_the_claim(served_elsewhere())),
            the_wake(of_the_claim(held())),
            the_wake(RuntimeExecutorUnready::Rpc(session_error_to_rpc(
                not_found()
            ))),
            the_fire(of_the_claim(served_elsewhere())),
            the_fire(of_the_claim(held())),
            the_fire(RuntimeExecutorUnready::Rpc(session_error_to_rpc(
                not_found()
            ))),
        ],
        [
            "never delivered here".to_string(),
            as_the_rpc_surface_answers(held()),
            as_the_rpc_surface_answers(not_found()),
            as_the_rpc_surface_answers(served_elsewhere()),
            as_the_rpc_surface_answers(held()),
            as_the_rpc_surface_answers(not_found()),
        ],
        "a wake: another runtime owner, a durable run held from resume, another refusal; a \
         fired occurrence: the same three"
    );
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
async fn an_rpc_wait_still_owes_its_wake_when_the_real_timer_completed_before_insert() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = realm_runtime(&temp, "rpc-held-wait-insert").await;
    runtime
        .ensure_schedule_host_started()
        .await
        .expect("start the real RPC schedule host");
    let item = open_item(&runtime).await;
    let service = runtime.workgraph_service().expect("WorkGraph service");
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
    let waits = meerkat::WorkWaitHost::new(runtime.workgraph_store());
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
    let scheduled = runtime
        .schedule_service()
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
        completed = runtime
            .schedule_service()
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
    let mut stored = stored_wait(&runtime, &opened).await;
    for _ in 0..1500 {
        if stored.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter)
            != meerkat::WorkWaitWakeState::NotOwed
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        stored = stored_wait(&runtime, &opened).await;
    }
    let actual_wake = stored.wake_state(meerkat::WorkWaitWakeRecipientKind::Waiter);
    let timer_after = runtime.schedule_service().get(&timer).await;
    let occurrences_after = runtime.schedule_service().list_occurrences(&timer).await;
    eprintln!(
        "HELD_INSERT final_wait={} wake={actual_wake:?} timer_after={timer_after:?} occurrences_after={occurrences_after:?}",
        serde_json::to_string(&stored).expect("stored wait receipt")
    );
    runtime.try_shutdown().await.expect("the runtime stops");
    assert_eq!(
        actual_wake,
        meerkat::WorkWaitWakeState::Owed,
        "an admitted wait must owe its wake after its real deadline even when the original timer completed before insert"
    );
}
