//! The host's side of waits: the store-wide sweeps, the timer a host lends,
//! and the tool that is offered only where a timer is installed.
//!
//! A host observes the STORE, every realm and namespace of it, in pages. It
//! arms a wait's deadline before the wait is recorded, is told when a close
//! may have left wakes owed, and reads the wakes it has yet to deliver. A
//! store that no host serves offers no `workgraph_wait`, and a sweep over a
//! store that never held a wait reads nothing and adds nothing.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::error::ToolError;
use meerkat_core::types::ToolCallView;
use meerkat_workgraph::{
    CurrentSessionWorkGraphToolDispatcher, GoalAttentionTarget, MemoryWorkGraphStore,
    OpenWorkWaitRequest, WORK_WAIT_OWNER_NOT_FOUND_AGE, WorkGraphHostedToolContract,
    WorkGraphService, WorkGraphStore, WorkGraphToolErrorCode, WorkGraphToolSurface, WorkNamespace,
    WorkOwnerKey, WorkWait, WorkWaitDeadlineOutcome, WorkWaitHost, WorkWaitId, WorkWaitStatus,
    WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError, WorkWaitTimerRequest,
    WorkWaitWakeDelivery, WorkWaitWakeDeliveryOutcome, WorkWaitWakeReason, WorkWaitWakeRecipient,
    WorkWaitWakeRecipientKind, WorkWaitWakeState, WorkWaitWakeTargetKind,
    handle_unscoped_workgraph_tools_call, offered_unscoped_workgraph_tools_list,
    offered_workgraph_tools_list, workgraph_tools_list,
};
use serde_json::value::RawValue;
use serde_json::{Value, json};

const WAIT: &str = "workgraph_wait";

/// A host's timer that records what it is asked. During `arm` it looks the
/// wait up in the store, so a row can tell that the deadline is armed before
/// the wait exists. A row can have it answer `arm` only at a time it names,
/// as a host that stalls between arming a deadline and answering does.
struct RecordingTimer {
    store: Arc<dyn WorkGraphStore>,
    refuse: AtomicBool,
    answer_arm_at: Mutex<Option<DateTime<Utc>>>,
    armed: Mutex<Vec<Armed>>,
    told_wakes_may_be_owed: AtomicUsize,
}

#[derive(Debug, Clone)]
struct Armed {
    request: WorkWaitTimerRequest,
    wait_existed: bool,
}

impl RecordingTimer {
    /// A recording timer installed in `store`'s slot, as a host that starts
    /// serving the store installs its own.
    fn install(store: &Arc<dyn WorkGraphStore>) -> Arc<Self> {
        let timer = Arc::new(Self {
            store: Arc::clone(store),
            refuse: AtomicBool::new(false),
            answer_arm_at: Mutex::new(None),
            armed: Mutex::new(Vec::new()),
            told_wakes_may_be_owed: AtomicUsize::new(0),
        });
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .install(timer.clone());
        timer
    }

    fn armed(&self) -> Vec<Armed> {
        self.armed.lock().expect("armed list").clone()
    }

    fn told(&self) -> usize {
        self.told_wakes_may_be_owed.load(Ordering::SeqCst)
    }

    fn schedule_id(wait_id: &WorkWaitId) -> String {
        format!("schedule-of-{wait_id}")
    }
}

#[async_trait::async_trait]
impl WorkWaitTimer for RecordingTimer {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        let wait_existed = self
            .store
            .get_wait(&request.realm_id, &request.namespace, &request.wait_id)
            .await
            .expect("the timer reads the store while it arms")
            .is_some();
        self.armed.lock().expect("armed list").push(Armed {
            request: request.clone(),
            wait_existed,
        });
        if self.refuse.load(Ordering::SeqCst) {
            return Err(WorkWaitTimerError::refused("the host is at its limit"));
        }
        let answer_at = *self.answer_arm_at.lock().expect("answer time");
        if let Some(answer_at) = answer_at {
            tokio::time::sleep((answer_at - Utc::now()).to_std().unwrap_or_default()).await;
        }
        Ok(WorkWaitTimerArmed::new(
            Self::schedule_id(&request.wait_id),
            WorkWaitWakeDelivery::Delivered,
            vec![
                WorkWaitWakeTargetKind::Session,
                WorkWaitWakeTargetKind::MobAgentOwner,
            ],
        ))
    }

    fn wakes_may_be_owed(&self) {
        self.told_wakes_may_be_owed.fetch_add(1, Ordering::SeqCst);
    }
}

fn memory_store() -> Arc<dyn WorkGraphStore> {
    Arc::new(MemoryWorkGraphStore::new())
}

fn sqlite_store(path: &std::path::Path) -> Arc<dyn WorkGraphStore> {
    Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(path).expect("open the store"))
}

fn scoped(store: &Arc<dyn WorkGraphStore>, realm: &str, namespace: &str) -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::clone(store),
        realm,
        WorkNamespace::new(namespace).expect("namespace"),
    )
}

async fn tool(service: &WorkGraphService, name: &str, args: Value) -> Value {
    handle_unscoped_workgraph_tools_call(service, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} through the tool surface: {error:?}"))
}

async fn open_item(service: &WorkGraphService, title: &str) -> Value {
    tool(service, "workgraph_create", json!({ "title": title })).await["item"].clone()
}

async fn close_item(service: &WorkGraphService, item: &Value) {
    tool(
        service,
        "workgraph_close",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "status": "completed",
        }),
    )
    .await;
}

fn label_waiter() -> Value {
    json!({ "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } })
}

/// A wait opened as an embedder opens one that observes deadlines by
/// itself: recorded, no timer asked.
async fn open_wait(
    service: &WorkGraphService,
    item: &Value,
    deadline_at: DateTime<Utc>,
) -> WorkWait {
    let request: OpenWorkWaitRequest = serde_json::from_value(json!({
        "id": item["id"],
        "until": "closed",
        "deadline_at": deadline_at,
        "waiter": label_waiter(),
    }))
    .expect("wait request");
    service.open_wait(request).await.expect("open the wait")
}

fn wait_args(item: &Value, deadline_at: DateTime<Utc>) -> Value {
    json!({
        "id": item["id"],
        "until": "closed",
        "deadline_at": deadline_at,
        "waiter": label_waiter(),
    })
}

async fn stored(store: &Arc<dyn WorkGraphStore>, wait: &WorkWait) -> WorkWait {
    store
        .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
        .await
        .expect("read the wait")
        .expect("the wait is stored")
}

fn names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(ToString::to_string))
        .collect()
}

fn ledger(path: &std::path::Path) -> Vec<(String, i64)> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the file to inspect it");
    let mut stmt = conn
        .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
        .expect("ledger query");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("ledger rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("ledger row")
}

/// One sweep ends every due wait of the store, in every realm and namespace,
/// however many pages they fill, and leaves the waits that are not due.
#[tokio::test]
async fn one_sweep_ends_every_due_wait_of_every_realm_and_leaves_the_rest() {
    let store = memory_store();
    let host = WorkWaitHost::new(Arc::clone(&store));
    let now = Utc::now();
    let scopes = [
        ("realm-a", "default"),
        ("realm-a", "ops"),
        ("realm-b", "default"),
        ("realm-b", "ops"),
    ];

    // The waits that are not due are opened first, so a list in order of
    // opening would fill its first pages with them.
    let mut not_due = Vec::new();
    for (realm, namespace) in scopes {
        let service = scoped(&store, realm, namespace);
        for index in 0..3 {
            let item = open_item(&service, &format!("later report {index}")).await;
            not_due.push(open_wait(&service, &item, now + Duration::hours(3)).await);
        }
    }
    let mut due = Vec::new();
    for (realm, namespace) in scopes {
        let service = scoped(&store, realm, namespace);
        for index in 0..3 {
            let item = open_item(&service, &format!("report {index}")).await;
            // Two deadlines, shared across realms: the list's order has to
            // tell waits with one deadline apart.
            let deadline = now + Duration::minutes(30 + i64::from(index % 2));
            due.push(open_wait(&service, &item, deadline).await);
        }
    }
    assert_eq!((due.len(), not_due.len()), (12, 12));

    // Pages of five: the twelve due waits fill three pages.
    let sweep = host
        .observe_due(now + Duration::hours(2), 5)
        .await
        .expect("the sweep");
    assert!(sweep.failures.is_empty(), "{:?}", sweep.failures);
    assert_eq!(
        (sweep.observed, sweep.ended),
        (12, 12),
        "one sweep observes and ends exactly the due waits of every realm and namespace"
    );
    for wait in &due {
        let now_stands = stored(&store, wait).await;
        assert!(
            matches!(now_stands.status, WorkWaitStatus::TimedOut { .. }),
            "a due wait of realm {} namespace {} is timed out: {:?}",
            wait.realm_id,
            wait.namespace,
            now_stands.status
        );
    }
    for wait in &not_due {
        assert_eq!(
            stored(&store, wait).await.status,
            WorkWaitStatus::Waiting,
            "a wait that is not due goes on in realm {} namespace {}",
            wait.realm_id,
            wait.namespace
        );
    }

    // Each timed-out wait owes its waiter one wake, in every realm, and the
    // owed list is read in pages too.
    let mut owed = Vec::new();
    let mut after = None;
    loop {
        let page = host
            .owed_wakes(after.as_ref(), 5)
            .await
            .expect("owed wakes");
        assert!(page.unreadable.is_empty(), "{:?}", page.unreadable);
        owed.extend(page.wakes);
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(owed.len(), 12, "{owed:?}");
    for wait in &due {
        let wake = owed
            .iter()
            .find(|owed| owed.wake.wait_id == wait.wait_id)
            .unwrap_or_else(|| panic!("the wake of {} is owed", wait.wait_id));
        assert_eq!(
            (&wake.realm_id, &wake.namespace, wake.deadline_at),
            (&wait.realm_id, &wait.namespace, wait.deadline_at)
        );
        assert_eq!(wake.wake.reason, WorkWaitWakeReason::DeadlinePassed);
        assert_eq!(wake.ended_at, now_millis(now + Duration::hours(2)));
    }

    // A second sweep at the same time finds nothing left to end.
    let again = host
        .observe_due(now + Duration::hours(2), 5)
        .await
        .expect("the second sweep");
    assert_eq!((again.observed, again.ended), (0, 0));
}

/// A time as a wait records it: whole milliseconds.
fn now_millis(at: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(at.timestamp_millis()).expect("a time in milliseconds")
}

/// A sweep over a file that never held a wait answers that nothing is due
/// and nothing is owed, and leaves the file's schema ledger as it was. The
/// same sweeps do read the file: once a wait is opened there, they end it
/// and list its wake.
#[tokio::test]
async fn a_sweep_over_a_file_that_never_held_a_wait_reads_nothing_and_adds_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let service = scoped(&store, "realm-a", "default");
    let host = WorkWaitHost::new(Arc::clone(&store));
    let item = open_item(&service, "report nobody waits for yet").await;
    let before = ledger(&path);
    assert_eq!(before.len(), 1, "only the WorkGraph domain: {before:?}");
    let now = Utc::now();

    let sweep = host
        .observe_due(now + Duration::days(1), 10)
        .await
        .expect("a sweep over a file without waits");
    assert_eq!((sweep.observed, sweep.ended), (0, 0));
    assert!(sweep.failures.is_empty(), "{:?}", sweep.failures);
    let owed = host
        .owed_wakes(None, 10)
        .await
        .expect("owed wakes of a file without waits");
    assert!(owed.wakes.is_empty() && owed.unreadable.is_empty() && owed.next.is_none());
    assert_eq!(
        ledger(&path),
        before,
        "neither sweep adds the waits' domain to the file"
    );

    // The same sweeps over the same file once it holds a wait.
    let wait = open_wait(&service, &item, now + Duration::hours(1)).await;
    assert_eq!(ledger(&path).len(), 2, "the first wait adds its domain");
    let sweep = host
        .observe_due(now + Duration::hours(2), 10)
        .await
        .expect("a sweep over the file with one due wait");
    assert!(sweep.failures.is_empty(), "{:?}", sweep.failures);
    assert_eq!((sweep.observed, sweep.ended), (1, 1));

    // The owed wake is read from the file by a host that starts later.
    drop((host, service, store));
    let host = WorkWaitHost::new(sqlite_store(&path));
    let owed = host.owed_wakes(None, 10).await.expect("owed wakes");
    assert_eq!(owed.wakes.len(), 1, "{:?}", owed.wakes);
    let wake = &owed.wakes[0];
    assert_eq!(wake.wake.wait_id, wait.wait_id);
    assert_eq!(wake.realm_id, "realm-a");
    assert_eq!(wake.namespace, WorkNamespace::default());
    assert_eq!(wake.deadline_at, wait.deadline_at);
    assert!(matches!(
        wake.wake.recipient,
        WorkWaitWakeRecipient::Waiter { .. }
    ));
    let recorded = host
        .record_wake_delivered(
            &wake.realm_id,
            &wake.namespace,
            &wake.wake.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the delivery report");
    assert_eq!(recorded, WorkWaitWakeDeliveryOutcome::Recorded);
    let owed = host.owed_wakes(None, 10).await.expect("owed wakes");
    assert!(owed.wakes.is_empty(), "{:?}", owed.wakes);
}

/// A wait row that cannot be read is reported by the sweep under its key and
/// hides no other wait: the readable ones are still ended.
#[tokio::test]
async fn an_unreadable_wait_is_reported_and_does_not_stop_the_sweep() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let host = WorkWaitHost::new(Arc::clone(&store));
    let now = Utc::now();
    let mut waits = Vec::new();
    for realm in ["realm-a", "realm-b"] {
        let service = scoped(&store, realm, "default");
        for index in 0..2 {
            let item = open_item(&service, &format!("report {index}")).await;
            waits.push(open_wait(&service, &item, now + Duration::minutes(30)).await);
        }
    }
    let broken = &waits[1];
    rusqlite::Connection::open(&path)
        .expect("open the file to damage one row")
        .execute(
            "UPDATE workgraph_waits SET wait_json = '{' WHERE wait_id = ?1",
            [broken.wait_id.as_str()],
        )
        .expect("damage one wait row");

    // Pages of one: the unreadable row has a page of its own to block.
    let sweep = host
        .observe_due(now + Duration::hours(1), 1)
        .await
        .expect("the sweep");
    assert_eq!(sweep.failures.len(), 1, "{:?}", sweep.failures);
    assert_eq!(
        (
            sweep.failures[0].realm_id.as_str(),
            sweep.failures[0].wait_id.as_str()
        ),
        (broken.realm_id.as_str(), broken.wait_id.as_str())
    );
    assert_eq!(
        (sweep.observed, sweep.ended),
        (3, 3),
        "the three readable waits are ended"
    );
}

/// The host's observation of one wait answers `None` for a wait the scope
/// does not hold, and the observation for one it holds.
#[tokio::test]
async fn observing_an_unknown_wait_answers_none() {
    let store = memory_store();
    let service = scoped(&store, "realm-a", "default");
    let host = WorkWaitHost::new(store);
    let now = Utc::now();
    let namespace = WorkNamespace::default();

    let unknown = host
        .observe_wait(
            "realm-a",
            &namespace,
            &WorkWaitId::new("wait_nobody_opened").expect("wait id"),
            now,
        )
        .await
        .expect("observing an unknown wait is not an error");
    assert!(unknown.is_none(), "{unknown:?}");

    let item = open_item(&service, "report").await;
    let wait = open_wait(&service, &item, now + Duration::hours(1)).await;
    let known = host
        .observe_wait("realm-a", &namespace, &wait.wait_id, now)
        .await
        .expect("observing a known wait")
        .expect("the wait is known");
    assert_eq!(known.outcome, WorkWaitDeadlineOutcome::NotDue);
    // The same wait id in another realm is another, unknown wait.
    let elsewhere = host
        .observe_wait("realm-b", &namespace, &wait.wait_id, now)
        .await
        .expect("observing the id in another realm");
    assert!(elsewhere.is_none(), "{elsewhere:?}");
    // A delivery report for a wait nobody opened records nothing.
    let nothing = host
        .record_wake_delivered(
            "realm-b",
            &namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("a delivery report for an unknown wait");
    assert_eq!(nothing, WorkWaitWakeDeliveryOutcome::NotOwed);
}

fn raw(args: &Value) -> Box<RawValue> {
    RawValue::from_string(args.to_string()).expect("raw tool arguments")
}

fn view<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
    ToolCallView {
        id: "call-wait-host-row",
        name,
        args,
    }
}

fn offered_by(dispatcher: &dyn AgentToolDispatcher) -> (bool, bool) {
    (
        dispatcher.tools().iter().any(|tool| tool.name == WAIT),
        dispatcher
            .tool_catalog()
            .iter()
            .any(|entry| entry.tool.name == WAIT),
    )
}

/// `workgraph_wait` is offered and served only while a host's timer is
/// installed for the store. With a timer, a call arms the deadline before
/// the wait exists and answers a receipt with what the timer answered.
#[tokio::test]
async fn the_wait_is_offered_only_while_a_timer_is_installed_and_arms_before_it_records() {
    let store = memory_store();
    let service = scoped(&store, "realm-a", "default");
    let surface = WorkGraphToolSurface::new(service.clone());
    let now = Utc::now();
    let item = open_item(&service, "report somebody will wait for").await;
    let args = wait_args(&item, now + Duration::hours(1));

    // No host serves the store: the hosted contract still defines the wait,
    // the released catalog does not list it, no list offers it, and a call
    // is refused.
    assert_eq!(WorkGraphHostedToolContract::Wait.name(), WAIT);
    assert!(!WorkGraphHostedToolContract::Wait.is_offered(&service));
    assert!(
        !names(&workgraph_tools_list())
            .iter()
            .any(|name| name == WAIT)
    );
    assert!(
        !names(&offered_workgraph_tools_list(&service))
            .iter()
            .any(|name| name == WAIT),
        "the wait is not offered where nothing fires its deadline"
    );
    assert!(
        !names(&offered_unscoped_workgraph_tools_list(&service))
            .iter()
            .any(|name| name == WAIT)
    );
    assert_eq!(offered_by(&surface), (false, false));
    let refused = handle_unscoped_workgraph_tools_call(&service, WAIT, &args)
        .await
        .expect_err("a wait where no timer is installed");
    assert_eq!(
        refused.code,
        WorkGraphToolErrorCode::CapabilityUnavailable,
        "{refused:?}"
    );
    let refused = surface
        .dispatch(view(WAIT, &raw(&args)))
        .await
        .map(|_| ())
        .expect_err("a wait through the surface where no timer is installed");
    assert!(
        matches!(&refused, ToolError::Unavailable { name, .. } if name == WAIT),
        "{refused:?}"
    );
    assert!(
        store
            .list_waiting_waits("realm-a", &WorkNamespace::default(), 8)
            .await
            .expect("waiting waits")
            .is_empty(),
        "a refused call opened no wait"
    );

    // A host installs its timer: the same lists, asked again, offer the
    // wait after the released catalog and before the status read (a read,
    // which needs no timer and was offered before one was installed), and
    // every other tool is listed as before.
    let timer = RecordingTimer::install(&store);
    assert!(WorkGraphHostedToolContract::Wait.is_offered(&service));
    let mut catalog_then_hosted = names(&workgraph_tools_list());
    catalog_then_hosted.push(WAIT.to_string());
    catalog_then_hosted.push(WorkGraphHostedToolContract::WaitStatus.name().to_string());
    catalog_then_hosted.push(WorkGraphHostedToolContract::Unblock.name().to_string());
    assert_eq!(
        names(&offered_workgraph_tools_list(&service)),
        catalog_then_hosted
    );
    assert!(
        names(&offered_unscoped_workgraph_tools_list(&service))
            .iter()
            .any(|name| name == WAIT)
    );
    assert_eq!(offered_by(&surface), (true, true));

    let receipt = tool(&service, WAIT, args.clone()).await;
    let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
    assert_eq!(wait.status, WorkWaitStatus::Waiting);
    assert_eq!(
        receipt["timer_schedule_id"],
        json!(RecordingTimer::schedule_id(&wait.wait_id)),
        "{receipt}"
    );
    assert_eq!(receipt["waiter_wake"], "delivered", "{receipt}");
    assert_eq!(
        receipt["delivered_recipient_kinds"],
        json!(["session", "mob_agent_owner"]),
        "{receipt}"
    );
    let armed = timer.armed();
    assert_eq!(armed.len(), 1, "{armed:?}");
    assert!(
        !armed[0].wait_existed,
        "the deadline is armed before the wait is recorded"
    );
    let request = &armed[0].request;
    assert_eq!(
        (
            &request.wait_id,
            request.realm_id.as_str(),
            &request.namespace,
            &request.item_id,
            request.deadline_at,
            &request.waiter
        ),
        (
            &wait.wait_id,
            "realm-a",
            &wait.namespace,
            &wait.item_id,
            wait.deadline_at,
            &wait.waiter
        )
    );
    assert_eq!(stored(&store, &wait).await, wait, "the wait is recorded");

    // The surface serves the wait too, with the same receipt shape.
    let outcome = surface
        .dispatch(view(WAIT, &raw(&args)))
        .await
        .expect("a wait through the surface with a timer installed");
    let through_surface: Value =
        serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON");
    assert_eq!(through_surface["waiter_wake"], "delivered");
    assert_eq!(timer.armed().len(), 2);

    // The host takes its timer back: unlisted and refused again, although
    // the caller saw the tool listed a moment ago.
    store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .clear();
    assert_eq!(offered_by(&surface), (false, false));
    let refused = handle_unscoped_workgraph_tools_call(&service, WAIT, &args)
        .await
        .expect_err("a wait after the timer was taken back");
    assert_eq!(refused.code, WorkGraphToolErrorCode::CapabilityUnavailable);
    assert_eq!(timer.armed().len(), 2, "no timer was asked");
}

/// A deadline the timer does not arm opens no wait: the call is refused and
/// nothing is recorded, in a file not even the waits' domain.
#[tokio::test]
async fn a_failed_arm_writes_no_wait() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let service = scoped(&store, "realm-a", "default");
        let timer = RecordingTimer::install(&store);
        timer.refuse.store(true, Ordering::SeqCst);
        let item = open_item(&service, "report").await;
        let args = wait_args(&item, Utc::now() + Duration::hours(1));

        let refused = handle_unscoped_workgraph_tools_call(&service, WAIT, &args)
            .await
            .expect_err("a wait whose deadline was not armed");
        assert_eq!(
            refused.code,
            WorkGraphToolErrorCode::CapabilityUnavailable,
            "{refused:?}"
        );
        assert!(
            refused.message.contains("the host is at its limit"),
            "the refusal carries the host's reason: {refused:?}"
        );
        assert_eq!(timer.armed().len(), 1, "the timer was asked once");
        assert!(
            store
                .list_waiting_waits("realm-a", &WorkNamespace::default(), 8)
                .await
                .expect("waiting waits")
                .is_empty(),
            "no wait was recorded"
        );
        // Closing the item afterwards owes nobody a wake.
        close_item(&service, &item).await;
        let owed = WorkWaitHost::new(store)
            .owed_wakes(None, 8)
            .await
            .expect("owed wakes");
        assert!(owed.wakes.is_empty(), "{:?}", owed.wakes);
        assert_eq!(timer.told(), 0);
    }
    assert_eq!(
        ledger(&path).len(),
        1,
        "a refused wait does not add the waits' domain to the file"
    );
}

/// A wait counts as due from its deadline in whole milliseconds, rounded up:
/// an observation inside the deadline's own millisecond does not time it
/// out, and one at that instant does. The timer is asked to fire at that
/// instant. A deadline at a whole millisecond is that instant itself.
#[tokio::test]
async fn a_wait_counts_as_due_from_its_deadline_rounded_up_to_the_millisecond() {
    let store = memory_store();
    let service = scoped(&store, "realm-a", "default");
    let timer = RecordingTimer::install(&store);
    let whole = DateTime::<Utc>::from_timestamp_millis(
        (Utc::now() + Duration::hours(1)).timestamp_millis(),
    )
    .expect("a whole millisecond");
    let host = WorkWaitHost::new(Arc::clone(&store));

    // A deadline 400 microseconds past a whole millisecond.
    let item = open_item(&service, "report with a deadline inside a millisecond").await;
    let deadline = whole + Duration::microseconds(400);
    let receipt = tool(&service, WAIT, wait_args(&item, deadline)).await;
    let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
    assert_eq!(
        wait.deadline_at, deadline,
        "the deadline is kept as it was given"
    );
    assert_eq!(wait.due_at(), whole + Duration::milliseconds(1));
    assert_eq!(
        timer.armed()[0].request.due_at(),
        wait.due_at(),
        "the timer is asked to fire at the instant the wait counts as due"
    );
    let inside = host
        .observe_wait(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            whole + Duration::microseconds(999),
        )
        .await
        .expect("observe inside the deadline's millisecond")
        .expect("the wait is stored");
    assert_eq!(
        inside.outcome,
        WorkWaitDeadlineOutcome::NotDue,
        "an observation after the deadline and inside its millisecond does not time the wait out"
    );
    let at_the_instant = host
        .observe_wait(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            wait.due_at(),
        )
        .await
        .expect("observe at the instant the wait is due")
        .expect("the wait is stored");
    assert_eq!(
        at_the_instant.outcome,
        WorkWaitDeadlineOutcome::TimedOutNoOwner,
        "{at_the_instant:?}"
    );

    // A deadline at a whole millisecond.
    let item = open_item(&service, "report with a deadline at a whole millisecond").await;
    let receipt = tool(&service, WAIT, wait_args(&item, whole)).await;
    let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
    assert_eq!(wait.due_at(), whole, "the same instant rounded down and up");
    assert_eq!(timer.armed()[1].request.due_at(), whole);
    let at_the_deadline = host
        .observe_wait(&wait.realm_id, &wait.namespace, &wait.wait_id, whole)
        .await
        .expect("observe at the deadline")
        .expect("the wait is stored");
    assert_eq!(
        at_the_deadline.outcome,
        WorkWaitDeadlineOutcome::TimedOutNoOwner,
        "{at_the_deadline:?}"
    );
}

/// A wait recorded before its deadline is left to its timer: the open does
/// not observe it, the receipt holds it waiting, and the timer is told
/// nothing.
#[tokio::test]
async fn an_open_recorded_before_its_deadline_is_left_to_its_timer() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let service = scoped(&store, "realm-a", "default");
        let timer = RecordingTimer::install(&store);
        let item = open_item(&service, "report").await;

        let receipt = tool(
            &service,
            WAIT,
            wait_args(&item, Utc::now() + Duration::hours(1)),
        )
        .await;

        let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
        assert_eq!(wait.status, WorkWaitStatus::Waiting);
        assert_eq!(stored(&store, &wait).await, wait);
        assert_eq!(
            timer.told(),
            0,
            "nothing is owed: the timer is told nothing"
        );
    }
}

/// A timer has one run, and a timer that became due before the wait was
/// recorded ran without finding it. A host that answers `arm` only after the
/// deadline stands for every such case: the open records the wait, finds it
/// due by the store's clock, observes it at once and tells the timer that a
/// wake may be owed. The receipt holds the wait as that observation left it.
/// The order is unchanged: the deadline is armed before the wait exists.
#[tokio::test]
async fn an_open_whose_wait_is_recorded_after_its_deadline_observes_that_wait_at_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let service = scoped(&store, "realm-a", "default");
        let timer = RecordingTimer::install(&store);
        let item = open_item(&service, "report whose wait is recorded late").await;
        let deadline = Utc::now() + Duration::milliseconds(150);
        *timer.answer_arm_at.lock().expect("answer time") =
            Some(deadline + Duration::milliseconds(20));

        let receipt = tool(&service, WAIT, wait_args(&item, deadline)).await;

        assert!(
            Utc::now() > deadline,
            "the wait was recorded after its deadline"
        );
        let armed = timer.armed();
        assert_eq!(armed.len(), 1, "{armed:?}");
        assert!(
            !armed[0].wait_existed,
            "the deadline is armed before the wait is recorded"
        );
        let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
        assert!(
            matches!(wait.status, WorkWaitStatus::TimedOut { owner: None, .. }),
            "the receipt holds the wait as the open's observation left it: {:?}",
            wait.status
        );
        assert_eq!(
            receipt["timer_schedule_id"],
            json!(RecordingTimer::schedule_id(&wait.wait_id)),
            "{receipt}"
        );
        let recorded = stored(&store, &wait).await;
        assert_eq!(
            recorded, wait,
            "the receipt and the store hold the same wait"
        );
        assert_eq!(
            recorded.wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Owed,
            "the waiter's wake is owed from the open's observation on"
        );
        assert_eq!(
            timer.told(),
            1,
            "the open tells the timer once that a wake may be owed"
        );
        let owed = WorkWaitHost::new(Arc::clone(&store))
            .owed_wakes(None, 8)
            .await
            .expect("owed wakes");
        assert_eq!(owed.wakes.len(), 1, "{:?}", owed.wakes);
    }
}

/// A wait whose deadline has passed and that nothing has observed is still
/// ended by its condition: the commit that closes its item judges the wait
/// by the item, not by the clock, and the waiter is owed the wake of a met
/// condition.
#[tokio::test]
async fn a_wait_past_its_deadline_that_nothing_observed_is_ended_by_its_condition() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let service = scoped(&store, "realm-a", "default");
        let timer = RecordingTimer::install(&store);
        let item = open_item(&service, "report closed after its wait's deadline").await;
        let deadline = Utc::now() + Duration::milliseconds(100);
        let wait = open_wait(&service, &item, deadline).await;
        tokio::time::sleep((deadline - Utc::now()).to_std().unwrap_or_default()).await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert_eq!(
            stored(&store, &wait).await.status,
            WorkWaitStatus::Waiting,
            "nothing observed the deadline"
        );

        close_item(&service, &item).await;

        let ended = stored(&store, &wait).await;
        assert!(
            matches!(ended.status, WorkWaitStatus::Satisfied { .. }),
            "{:?}",
            ended.status
        );
        let wakes = ended.undelivered_wakes();
        assert_eq!(wakes.len(), 1, "{wakes:?}");
        assert_eq!(wakes[0].reason, WorkWaitWakeReason::ConditionMet);
        assert_eq!(timer.told(), 1, "the close told the timer once");
    }
}

/// The close of an item somebody waits for tells the host's timer once,
/// after the commit, that wakes may be owed, and the owed list then holds
/// the waiter's wake. The close of an item nobody waits for tells nobody,
/// and a close where no timer is installed still closes.
#[tokio::test]
async fn closing_a_waited_item_tells_the_timer_once_after_the_commit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let kind = store.kind();
        let service = scoped(&store, "realm-a", "default");
        let host = WorkWaitHost::new(Arc::clone(&store));
        let timer = RecordingTimer::install(&store);
        let now = Utc::now();
        let waited = open_item(&service, "report somebody waits for").await;
        let other = open_item(&service, "report nobody waits for").await;
        let receipt = tool(&service, WAIT, wait_args(&waited, now + Duration::hours(1))).await;
        let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
        assert_eq!(timer.told(), 0, "{kind}: opening a wait owes no wake");

        close_item(&service, &other).await;
        assert_eq!(
            timer.told(),
            0,
            "{kind}: the close of an item nobody waits for tells nobody"
        );

        close_item(&service, &waited).await;
        assert_eq!(
            timer.told(),
            1,
            "{kind}: the close of the waited item tells the timer once"
        );
        let owed = host.owed_wakes(None, 8).await.expect("owed wakes");
        assert_eq!(owed.wakes.len(), 1, "{kind}: {:?}", owed.wakes);
        let wake = &owed.wakes[0];
        assert_eq!(wake.wake.wait_id, wait.wait_id);
        assert_eq!(wake.wake.reason, WorkWaitWakeReason::ConditionMet);
        assert_eq!(
            wake.wake.recipient,
            WorkWaitWakeRecipient::Waiter {
                target: wait.waiter
            }
        );

        // No timer installed: a close that ends a wait is still a close.
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .clear();
        let unhosted = open_item(&service, "report waited for with no host").await;
        open_wait(&service, &unhosted, now + Duration::hours(1)).await;
        close_item(&service, &unhosted).await;
        assert_eq!(timer.told(), 1, "{kind}: a timer taken back is not told");
        let owed = host.owed_wakes(None, 8).await.expect("owed wakes");
        assert_eq!(owed.wakes.len(), 2, "{kind}: {:?}", owed.wakes);
    }
}

/// A caller's view of the store is the same store for the host's timer. A
/// service bound to a caller writes through the store's view for that
/// caller, which records the caller with every event; the view shares the
/// timer slot of the store it is a view of. So the view's slot answers the
/// timer the host installed, a wait opened through the view arms it, and
/// the close of a waited item through the view tells it once. A view with
/// a slot of its own would be a store no host serves: no wait could be
/// opened through it and its closes would tell nobody.
#[tokio::test]
async fn a_callers_view_of_the_store_arms_and_tells_the_hosts_timer() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let kind = store.kind();
        let timer = RecordingTimer::install(&store);
        let caller = WorkOwnerKey::label("calling-worker").expect("label key");
        let service = scoped(&store, "realm-a", "default")
            .for_caller(caller.clone())
            .await
            .expect("a service bound to the caller");
        assert_eq!(
            service.caller(),
            Some(&caller),
            "{kind}: the service writes through the caller's view"
        );
        let installed = service
            .store()
            .wait_timer_slot()
            .expect("the view keeps a timer slot")
            .installed();
        assert!(
            installed.is_some(),
            "{kind}: the view's slot answers the timer the host installed in the store"
        );

        let now = Utc::now();
        let host = WorkWaitHost::new(Arc::clone(&store));
        let waited = open_item(&service, "report somebody waits for").await;
        let receipt = tool(&service, WAIT, wait_args(&waited, now + Duration::hours(1))).await;
        let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
        assert_eq!(
            timer.armed().len(),
            1,
            "{kind}: the wait opened through the view armed the host's timer"
        );
        assert_eq!(timer.armed()[0].request.wait_id, wait.wait_id);

        // A wait set through the view fires: the close through the view
        // ends it, tells the host's timer once, and its wake is owed.
        close_item(&service, &waited).await;
        assert_eq!(
            timer.told(),
            1,
            "{kind}: the close through the view tells the host's timer once"
        );
        let owed = host.owed_wakes(None, 8).await.expect("owed wakes");
        assert_eq!(owed.wakes.len(), 1, "{kind}: {:?}", owed.wakes);
        assert_eq!(owed.wakes[0].wake.wait_id, wait.wait_id);
        assert_eq!(owed.wakes[0].wake.reason, WorkWaitWakeReason::ConditionMet);

        // A wait set through the store itself sees a write through the
        // view: the view writes the same store.
        let unbound = scoped(&store, "realm-a", "default");
        let other = open_item(&unbound, "report waited for through the store").await;
        let other_wait = open_wait(&unbound, &other, now + Duration::hours(1)).await;
        close_item(&service, &other).await;
        assert_eq!(
            timer.told(),
            2,
            "{kind}: the view's close of an item waited for through the store tells the timer"
        );
        let owed = host.owed_wakes(None, 8).await.expect("owed wakes");
        assert!(
            owed.wakes
                .iter()
                .any(|owed| owed.wake.wait_id == other_wait.wait_id),
            "{kind}: {:?}",
            owed.wakes
        );
    }
}

/// A mob member's waiter is the member, not one of its sessions: tools bound
/// to an owner key record that owner as the waiter and no session id, and an
/// agent still cannot name the waiter.
#[tokio::test]
async fn tools_bound_to_an_owner_record_that_owner_as_the_waiter() {
    let store = memory_store();
    let service = scoped(&store, "realm-a", "default");
    let timer = RecordingTimer::install(&store);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member owner key");
    let inner: Arc<dyn AgentToolDispatcher> = Arc::new(WorkGraphToolSurface::new(service.clone()));
    let member_tools = CurrentSessionWorkGraphToolDispatcher::for_owner(inner, member.clone());
    let item = open_item(&service, "report the member waits for").await;
    let deadline = Utc::now() + Duration::hours(1);

    // The member is offered the wait without a waiter argument.
    let offered = member_tools.tools();
    let definition = offered
        .iter()
        .find(|tool| tool.name == WAIT)
        .expect("the member is offered the wait");
    assert!(
        definition.input_schema["properties"]
            .get("waiter")
            .is_none(),
        "{}",
        definition.input_schema
    );

    // A call that names a waiter is refused, whoever it names.
    let named = raw(&wait_args(&item, deadline));
    let refused = member_tools
        .dispatch(view(WAIT, &named))
        .await
        .map(|_| ())
        .expect_err("a member's wait that names a waiter");
    assert!(
        matches!(
            &refused,
            ToolError::InvalidArguments { name, reason } if name == WAIT && reason.contains("waiter")
        ),
        "{refused:?}"
    );
    assert!(timer.armed().is_empty(), "a refused call arms nothing");

    // A call that names nobody opens a wait whose waiter is the member.
    let unnamed = raw(&json!({
        "id": item["id"],
        "until": "closed",
        "deadline_at": deadline,
    }));
    let outcome = member_tools
        .dispatch(view(WAIT, &unnamed))
        .await
        .expect("a member's wait that names nobody");
    let receipt: Value =
        serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON");
    assert_eq!(
        receipt["wait"]["waiter"],
        json!({ "kind": "owner", "owner_key": { "kind": "agent", "id": "mob/crew/agent/scout" } }),
        "{receipt}"
    );
    assert!(
        !receipt["wait"]["waiter"].to_string().contains("session"),
        "the waiter of a member holds no session id: {receipt}"
    );
    let wait: WorkWait = serde_json::from_value(receipt["wait"].clone()).expect("the wait");
    let expected = GoalAttentionTarget::Owner { owner_key: member };
    assert_eq!(stored(&store, &wait).await.waiter, expected);
    let armed = timer.armed();
    assert_eq!(armed.len(), 1, "{armed:?}");
    assert_eq!(armed[0].request.waiter, expected);
    assert_eq!(
        WorkWaitWakeTargetKind::of_target(&armed[0].request.waiter),
        WorkWaitWakeTargetKind::MobAgentOwner
    );
}

/// An item that `owning-worker` has claimed, so that a timeout owes its
/// owner a wake too.
async fn claimed_item(service: &WorkGraphService, title: &str) -> Value {
    let created = open_item(service, title).await;
    tool(
        service,
        "workgraph_claim",
        json!({
            "id": created["id"],
            "expected_revision": created["revision"],
            "owner": { "key": { "kind": "label", "id": "owning-worker" } },
        }),
    )
    .await["item"]
        .clone()
}

/// The recipients of the wakes the store owes, in the order it lists them.
async fn owed_recipients(host: &WorkWaitHost) -> Vec<WorkWaitWakeRecipientKind> {
    let page = host.owed_wakes(None, 8).await.expect("owed wakes");
    assert!(page.unreadable.is_empty(), "{:?}", page.unreadable);
    page.wakes
        .iter()
        .map(|owed| owed.wake.recipient.kind())
        .collect()
}

/// How the waiter's and the owner's wake of a wait stand.
fn wake_states(wait: &WorkWait) -> (WorkWaitWakeState, WorkWaitWakeState) {
    (
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
        wait.wake_state(WorkWaitWakeRecipientKind::Owner),
    )
}

/// A wait of `realm-a` that timed out while its item was claimed: it owes
/// its waiter and the item's owner one wake each.
async fn timed_out_wait_owing_both_wakes(
    store: &Arc<dyn WorkGraphStore>,
    host: &WorkWaitHost,
) -> WorkWait {
    let service = scoped(store, "realm-a", "default");
    let now = Utc::now();
    let item = claimed_item(&service, "report that runs late").await;
    let wait = open_wait(&service, &item, now + Duration::hours(1)).await;
    let sweep = host
        .observe_due(now + Duration::hours(2), 8)
        .await
        .expect("the sweep");
    assert!(sweep.failures.is_empty(), "{:?}", sweep.failures);
    assert_eq!((sweep.observed, sweep.ended), (1, 1));
    let wait = stored(store, &wait).await;
    assert_eq!(
        wake_states(&wait),
        (WorkWaitWakeState::Owed, WorkWaitWakeState::Owed)
    );
    assert_eq!(
        owed_recipients(host).await,
        vec![
            WorkWaitWakeRecipientKind::Waiter,
            WorkWaitWakeRecipientKind::Owner
        ]
    );
    wait
}

/// What holds once the waiter's wake of `wait` ended as undeliverable while
/// the owner's is still owed: the wait reads so, and the store owes the
/// owner's wake alone.
async fn assert_the_waiters_wake_ended_and_the_owners_is_owed(
    store: &Arc<dyn WorkGraphStore>,
    host: &WorkWaitHost,
    wait: &WorkWait,
    whence: &str,
) {
    let now_stands = stored(store, wait).await;
    assert_eq!(
        wake_states(&now_stands),
        (WorkWaitWakeState::Undeliverable, WorkWaitWakeState::Owed),
        "{whence}: the wait says how each of its wakes stands"
    );
    let page = host.owed_wakes(None, 8).await.expect("owed wakes");
    assert!(page.unreadable.is_empty(), "{:?}", page.unreadable);
    assert_eq!(page.wakes.len(), 1, "{whence}: {:?}", page.wakes);
    assert_eq!(page.wakes[0].wake.wait_id, wait.wait_id);
    assert!(
        matches!(
            page.wakes[0].wake.recipient,
            WorkWaitWakeRecipient::Owner { .. }
        ),
        "{whence}: the wake still owed is the owner's: {:?}",
        page.wakes[0].wake
    );
    assert_eq!(
        now_stands.undelivered_wakes(),
        vec![page.wakes[0].wake.clone()],
        "{whence}: an ended wake is not one the wait has yet to deliver"
    );
}

/// The count of owed wakes the file keeps next to a wait's row.
fn owed_count_in_the_file(path: &std::path::Path, wait: &WorkWait) -> i64 {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open the file to inspect it")
        .query_row(
            "SELECT undelivered_wakes FROM workgraph_waits WHERE wait_id = ?1",
            [wait.wait_id.as_str()],
            |row| row.get(0),
        )
        .expect("the wait's row")
}

/// Times a wait out with both wakes owed, ends the waiter's wake as
/// undeliverable and reports it again, in `store`. Answers the wait.
async fn end_the_waiters_wake_as_undeliverable(store: &Arc<dyn WorkGraphStore>) -> WorkWait {
    let kind = store.kind();
    let host = WorkWaitHost::new(Arc::clone(store));
    let wait = timed_out_wait_owing_both_wakes(store, &host).await;

    let ended = host
        .record_wake_undeliverable(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the report that the waiter can never be woken");
    assert_eq!(
        ended,
        WorkWaitWakeDeliveryOutcome::EndedUndeliverable,
        "{kind}: the report ends the owed wake"
    );
    let after = stored(store, &wait).await;
    assert_eq!(
        after.revision(),
        wait.revision() + 1,
        "{kind}: ending a wake is one change of the wait"
    );
    assert_the_waiters_wake_ended_and_the_owners_is_owed(store, &host, &wait, &kind.to_string())
        .await;

    // A second report finds the wake ended and changes nothing.
    let again = host
        .record_wake_undeliverable(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the second report");
    assert_eq!(
        again,
        WorkWaitWakeDeliveryOutcome::AlreadyUndeliverable,
        "{kind}"
    );
    assert_eq!(
        stored(store, &wait).await,
        after,
        "{kind}: a second report changes nothing, the revision included"
    );

    // Nor does a delivery report make an ended wake a delivered one.
    let late = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("a delivery report for the ended wake");
    assert_eq!(
        late,
        WorkWaitWakeDeliveryOutcome::AlreadyUndeliverable,
        "{kind}"
    );
    assert_eq!(stored(store, &wait).await, after, "{kind}");

    // A wait nobody opened owes no wake that could end.
    let nothing = host
        .record_wake_undeliverable(
            "realm-b",
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("a report for an unknown wait");
    assert_eq!(nothing, WorkWaitWakeDeliveryOutcome::NotOwed, "{kind}");
    wait
}

/// A wake whose recipient can never be woken ends, once: the wait says it
/// is undeliverable, the store no longer owes it, and the other recipient's
/// wake stays owed and is delivered as before. In a file the same holds
/// after the file is opened again.
#[tokio::test]
async fn a_wake_that_can_never_be_delivered_ends_once_and_is_no_longer_owed() {
    end_the_waiters_wake_as_undeliverable(&memory_store()).await;

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let wait = end_the_waiters_wake_as_undeliverable(&store).await;
    assert_eq!(
        owed_count_in_the_file(&path, &wait),
        1,
        "the file counts the owner's wake alone as owed"
    );

    // A host that starts later reads the same from the file.
    drop(store);
    let store = sqlite_store(&path);
    let host = WorkWaitHost::new(Arc::clone(&store));
    assert_the_waiters_wake_ended_and_the_owners_is_owed(
        &store,
        &host,
        &wait,
        "after the file is opened again",
    )
    .await;

    // The owner's wake is delivered as before; a delivered wake is never
    // labelled undeliverable afterwards.
    let delivered = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Owner,
        )
        .await
        .expect("the delivery report for the owner's wake");
    assert_eq!(delivered, WorkWaitWakeDeliveryOutcome::Recorded);
    let relabelled = host
        .record_wake_undeliverable(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Owner,
        )
        .await
        .expect("an undeliverable report for the delivered wake");
    assert_eq!(relabelled, WorkWaitWakeDeliveryOutcome::AlreadyDelivered);
    assert_eq!(
        wake_states(&stored(&store, &wait).await),
        (
            WorkWaitWakeState::Undeliverable,
            WorkWaitWakeState::Delivered
        )
    );
    assert!(owed_recipients(&host).await.is_empty());
    assert_eq!(owed_count_in_the_file(&path, &wait), 0);
}

/// The record of a wait carries a wake's undeliverable end. A record written
/// before a wait could carry one, without those members, still reads: no
/// wake of it ended, and what it owed is still owed.
#[tokio::test]
async fn a_wait_record_carries_an_undeliverable_end_and_one_written_without_it_still_reads() {
    const MEMBERS: [&str; 2] = ["waiter_wake_undeliverable", "owner_wake_undeliverable"];
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let host = WorkWaitHost::new(Arc::clone(&store));
    let wait = timed_out_wait_owing_both_wakes(&store, &host).await;

    // The record without the members, read as JSON and from the file.
    let mut record = serde_json::to_value(&wait).expect("the wait as JSON");
    let state = record["machine_state"]
        .as_object_mut()
        .expect("the record holds the wait's lifecycle state");
    for member in MEMBERS {
        state.remove(member);
    }
    let read: WorkWait =
        serde_json::from_value(record.clone()).expect("a record without the members reads");
    assert_eq!(read, wait);
    assert_eq!(
        wake_states(&read),
        (WorkWaitWakeState::Owed, WorkWaitWakeState::Owed)
    );
    let rewritten = rusqlite::Connection::open(&path)
        .expect("open the file to rewrite one row")
        .execute(
            "UPDATE workgraph_waits SET wait_json = ?1 WHERE wait_id = ?2",
            [record.to_string().as_str(), wait.wait_id.as_str()],
        )
        .expect("rewrite the wait's row without the members");
    assert_eq!(rewritten, 1);
    assert_eq!(
        stored(&store, &wait).await,
        wait,
        "the store reads the row written without the members"
    );
    assert_eq!(
        owed_recipients(&host).await,
        vec![
            WorkWaitWakeRecipientKind::Waiter,
            WorkWaitWakeRecipientKind::Owner
        ]
    );

    // The waiter's wake of that row ends, and the record carries the end.
    host.record_wake_undeliverable(
        &wait.realm_id,
        &wait.namespace,
        &wait.wait_id,
        WorkWaitWakeRecipientKind::Waiter,
    )
    .await
    .expect("the report that the waiter can never be woken");
    let after = stored(&store, &wait).await;
    let record = serde_json::to_value(&after).expect("the wait as JSON");
    assert_eq!(
        MEMBERS.map(|member| record["machine_state"][member].clone()),
        [json!(true), json!(false)],
        "the record carries how each wake ended: {record}"
    );
    let read: WorkWait = serde_json::from_value(record).expect("the record reads");
    assert_eq!(read, after);
    assert_eq!(
        wake_states(&read),
        (WorkWaitWakeState::Undeliverable, WorkWaitWakeState::Owed)
    );
    let row: String =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the file to inspect it")
            .query_row(
                "SELECT wait_json FROM workgraph_waits WHERE wait_id = ?1",
                [wait.wait_id.as_str()],
                |row| row.get(0),
            )
            .expect("the wait's row");
    let row: Value = serde_json::from_str(&row).expect("the row as JSON");
    assert_eq!(
        row["machine_state"]["waiter_wake_undeliverable"],
        json!(true),
        "{row}"
    );
}

/// The carrier ids the owed wakes of the store carry, in the order it lists
/// the wakes.
async fn owed_carriers(host: &WorkWaitHost) -> Vec<Option<String>> {
    let page = host.owed_wakes(None, 8).await.expect("owed wakes");
    assert!(page.unreadable.is_empty(), "{:?}", page.unreadable);
    page.wakes
        .iter()
        .map(|owed| owed.carrier_schedule_id.clone())
        .collect()
}

/// Records a carrier's schedule id on a wait that owes both wakes, in
/// `store`. Answers the wait as it stood before and the id.
async fn record_a_carrier_on_a_wait(store: &Arc<dyn WorkGraphStore>) -> (WorkWait, String) {
    let kind = store.kind();
    let host = WorkWaitHost::new(Arc::clone(store));
    let wait = timed_out_wait_owing_both_wakes(store, &host).await;
    assert_eq!(wait.wake_carrier_schedule_id, None, "{kind}");
    assert_eq!(owed_carriers(&host).await, vec![None, None], "{kind}");
    let record = serde_json::to_value(&wait).expect("the wait as JSON");
    assert!(
        record.get("wake_carrier_schedule_id").is_none(),
        "{kind}: a wait no carrier was armed for is written without the member: {record}"
    );

    let carrier = format!("carrier-of-{}", wait.wait_id);
    let held = host
        .record_wake_carrier(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            Some(&carrier),
        )
        .await
        .expect("the host records the carrier it armed");
    assert!(held, "{kind}: the scope holds the wait");
    let after = stored(store, &wait).await;
    assert_eq!(
        after.wake_carrier_schedule_id.as_deref(),
        Some(carrier.as_str()),
        "{kind}: the record holds the carrier's schedule id"
    );
    let mut lifecycle = after.clone();
    lifecycle.wake_carrier_schedule_id = None;
    assert_eq!(
        lifecycle, wait,
        "{kind}: recording a carrier changes nothing else of the wait, its revision included"
    );
    assert_eq!(
        owed_carriers(&host).await,
        vec![Some(carrier.clone()), Some(carrier.clone())],
        "{kind}: each owed wake of the wait carries the id"
    );
    assert_eq!(
        host.wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("the host reads the wait"),
        Some(after),
        "{kind}"
    );

    // A wait nobody opened holds no carrier.
    let unknown = host
        .record_wake_carrier("realm-b", &wait.namespace, &wait.wait_id, Some(&carrier))
        .await
        .expect("a report for an unknown wait");
    assert!(!unknown, "{kind}: the scope holds no such wait");
    assert_eq!(
        host.wait("realm-b", &wait.namespace, &wait.wait_id)
            .await
            .expect("the host reads an unknown wait"),
        None,
        "{kind}"
    );
    (wait, carrier)
}

/// What holds once the host removed the carrier's id from `wait`: the wait
/// reads as it did before a carrier was armed.
async fn remove_the_carrier_of_a_wait(store: &Arc<dyn WorkGraphStore>, wait: &WorkWait) {
    let kind = store.kind();
    let host = WorkWaitHost::new(Arc::clone(store));
    let held = host
        .record_wake_carrier(&wait.realm_id, &wait.namespace, &wait.wait_id, None)
        .await
        .expect("the host removes the carrier it deleted");
    assert!(held, "{kind}");
    assert_eq!(
        &stored(store, wait).await,
        wait,
        "{kind}: the wait reads as it did before a carrier was armed"
    );
    assert_eq!(owed_carriers(&host).await, vec![None, None], "{kind}");
}

/// The record of a wait holds the id of the schedule a host armed to carry
/// its wakes: the host records it, each owed wake of the wait carries it,
/// and the host removes it. It is an address, not a lifecycle fact:
/// recording and removing it leave the wait's lifecycle state and revision
/// as they were. A file keeps it when it is opened again.
#[tokio::test]
async fn a_wait_record_holds_its_carriers_schedule_id_until_the_host_removes_it() {
    let store = memory_store();
    let (wait, _) = record_a_carrier_on_a_wait(&store).await;
    remove_the_carrier_of_a_wait(&store, &wait).await;

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let (wait, carrier) = record_a_carrier_on_a_wait(&store).await;
    assert_eq!(
        owed_count_in_the_file(&path, &wait),
        2,
        "the file still counts both wakes as owed"
    );

    // A host that starts later reads the id from the file.
    drop(store);
    let store = sqlite_store(&path);
    let host = WorkWaitHost::new(Arc::clone(&store));
    assert_eq!(
        stored(&store, &wait)
            .await
            .wake_carrier_schedule_id
            .as_deref(),
        Some(carrier.as_str()),
        "after the file is opened again"
    );
    assert_eq!(
        owed_carriers(&host).await,
        vec![Some(carrier.clone()), Some(carrier)],
        "after the file is opened again"
    );
    remove_the_carrier_of_a_wait(&store, &wait).await;
    assert_eq!(owed_count_in_the_file(&path, &wait), 2);
}

/// The age after which a wake whose owner is never found may end, as the
/// tests add it to a deadline.
fn owner_not_found_age() -> Duration {
    Duration::from_std(WORK_WAIT_OWNER_NOT_FOUND_AGE).expect("the age as a chrono duration")
}

/// Times a wait out with both wakes owed and reports the waiter's owner as
/// not found, in `store`: before the wait's deadline plus the age, then past
/// it, then again. Answers the wait as it stood before the reports.
async fn end_the_waiters_wake_as_owner_not_found(store: &Arc<dyn WorkGraphStore>) -> WorkWait {
    let kind = store.kind();
    let host = WorkWaitHost::new(Arc::clone(store));
    let wait = timed_out_wait_owing_both_wakes(store, &host).await;
    let age = owner_not_found_age();
    assert_eq!(age, Duration::days(7), "the age is seven days");
    let report = |recipient, observed_at| {
        let host = host.clone();
        let wait = wait.clone();
        async move {
            host.record_wake_owner_not_found(
                &wait.realm_id,
                &wait.namespace,
                &wait.wait_id,
                recipient,
                observed_at,
            )
            .await
            .expect("the report that no host finds the owner")
        }
    };

    // Before the deadline plus the age the wake stays owed, however often
    // its owner is reported as not found, and nothing is written.
    for early in [
        wait.deadline_at,
        wait.deadline_at + Duration::hours(2),
        wait.deadline_at + age - Duration::milliseconds(1),
    ] {
        assert_eq!(
            report(WorkWaitWakeRecipientKind::Waiter, early).await,
            WorkWaitWakeDeliveryOutcome::OwnerNotFoundTooEarly,
            "{kind}: a report at {early}"
        );
        assert_eq!(
            stored(store, &wait).await,
            wait,
            "{kind}: an early report changes nothing, the revision included"
        );
    }
    assert_eq!(
        owed_recipients(&host).await,
        vec![
            WorkWaitWakeRecipientKind::Waiter,
            WorkWaitWakeRecipientKind::Owner
        ],
        "{kind}"
    );

    // Past it the wake ends, once, with its own reason.
    let late = wait.deadline_at + age + Duration::milliseconds(1);
    assert_eq!(
        report(WorkWaitWakeRecipientKind::Waiter, late).await,
        WorkWaitWakeDeliveryOutcome::EndedOwnerNotFound,
        "{kind}: the report ends the owed wake"
    );
    let after = stored(store, &wait).await;
    assert_eq!(
        after.revision(),
        wait.revision() + 1,
        "{kind}: ending a wake is one change of the wait"
    );
    assert_eq!(
        wake_states(&after),
        (WorkWaitWakeState::OwnerNotFound, WorkWaitWakeState::Owed),
        "{kind}: the wait says how each of its wakes stands"
    );
    assert_eq!(
        owed_recipients(&host).await,
        vec![WorkWaitWakeRecipientKind::Owner],
        "{kind}: the ended wake left the owed list"
    );
    assert_eq!(after.undelivered_wakes().len(), 1, "{kind}");

    // A second report, and a report of any other kind, find the wake ended
    // and change nothing.
    assert_eq!(
        report(WorkWaitWakeRecipientKind::Waiter, late + age).await,
        WorkWaitWakeDeliveryOutcome::AlreadyOwnerNotFound,
        "{kind}"
    );
    let delivered = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("a delivery report for the ended wake");
    assert_eq!(
        delivered,
        WorkWaitWakeDeliveryOutcome::AlreadyOwnerNotFound,
        "{kind}"
    );
    let undeliverable = host
        .record_wake_undeliverable(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("an undeliverable report for the ended wake");
    assert_eq!(
        undeliverable,
        WorkWaitWakeDeliveryOutcome::AlreadyOwnerNotFound,
        "{kind}"
    );
    assert_eq!(stored(store, &wait).await, after, "{kind}");

    // A wait nobody opened owes no wake that could end.
    let nothing = host
        .record_wake_owner_not_found(
            "realm-b",
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
            late,
        )
        .await
        .expect("a report for an unknown wait");
    assert_eq!(nothing, WorkWaitWakeDeliveryOutcome::NotOwed, "{kind}");
    wait
}

/// A wake whose owner no host finds ends only once the wait's deadline plus
/// the fixed age has passed, once, with a reason of its own: the wait says
/// owner not found, the store no longer owes the wake, and the other
/// recipient's wake stays owed and is delivered as before. A file keeps the
/// end when it is opened again, and a record written without the two
/// members reads with no wake ended so.
#[tokio::test]
async fn a_wake_whose_owner_is_never_found_ends_once_after_the_age_and_is_no_longer_owed() {
    end_the_waiters_wake_as_owner_not_found(&memory_store()).await;

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let wait = end_the_waiters_wake_as_owner_not_found(&store).await;
    assert_eq!(
        owed_count_in_the_file(&path, &wait),
        1,
        "the file counts the owner's wake alone as owed"
    );

    // A host that starts later reads the same from the file.
    drop(store);
    let store = sqlite_store(&path);
    let host = WorkWaitHost::new(Arc::clone(&store));
    let reopened = stored(&store, &wait).await;
    assert_eq!(
        wake_states(&reopened),
        (WorkWaitWakeState::OwnerNotFound, WorkWaitWakeState::Owed),
        "after the file is opened again"
    );
    assert_eq!(
        owed_recipients(&host).await,
        vec![WorkWaitWakeRecipientKind::Owner],
        "after the file is opened again"
    );

    // The record carries the end; one written without the members reads.
    const MEMBERS: [&str; 2] = ["waiter_wake_owner_not_found", "owner_wake_owner_not_found"];
    let record = serde_json::to_value(&reopened).expect("the wait as JSON");
    assert_eq!(
        MEMBERS.map(|member| record["machine_state"][member].clone()),
        [json!(true), json!(false)],
        "the record carries how each wake ended: {record}"
    );
    let mut earlier = serde_json::to_value(&wait).expect("the wait as JSON");
    let state = earlier["machine_state"]
        .as_object_mut()
        .expect("the record holds the wait's lifecycle state");
    for member in MEMBERS {
        assert!(state.remove(member).is_some(), "the record holds {member}");
    }
    let read: WorkWait =
        serde_json::from_value(earlier).expect("a record without the members reads");
    assert_eq!(read, wait);
    assert_eq!(
        wake_states(&read),
        (WorkWaitWakeState::Owed, WorkWaitWakeState::Owed)
    );

    // The owner's wake is delivered as before; a delivered wake is never
    // relabelled, however late its owner is reported as not found.
    let delivered = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Owner,
        )
        .await
        .expect("the delivery report for the owner's wake");
    assert_eq!(delivered, WorkWaitWakeDeliveryOutcome::Recorded);
    let relabelled = host
        .record_wake_owner_not_found(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Owner,
            wait.deadline_at + owner_not_found_age() * 3,
        )
        .await
        .expect("an owner-not-found report for the delivered wake");
    assert_eq!(relabelled, WorkWaitWakeDeliveryOutcome::AlreadyDelivered);
    assert_eq!(
        wake_states(&stored(&store, &wait).await),
        (
            WorkWaitWakeState::OwnerNotFound,
            WorkWaitWakeState::Delivered
        )
    );
    assert!(owed_recipients(&host).await.is_empty());
    assert_eq!(owed_count_in_the_file(&path, &wait), 0);
}

/// A host that stops takes back its own timer and no other: the timer a
/// host that started later installed stays, so the waits opened from then on
/// are still armed.
#[tokio::test]
async fn a_stopping_host_takes_back_only_its_own_timer() {
    let store = memory_store();
    let slot = store
        .wait_timer_slot()
        .expect("the store keeps a timer slot");
    let earlier: Arc<dyn WorkWaitTimer> = RecordingTimer::install(&store);
    let later: Arc<dyn WorkWaitTimer> = RecordingTimer::install(&store);

    assert!(
        !slot.clear_if(&earlier),
        "the earlier host's timer is no longer the installed one"
    );
    assert!(
        slot.installed().is_some(),
        "the later host's timer stays installed"
    );
    assert!(
        slot.clear_if(&later),
        "the later host takes its own timer back"
    );
    assert!(slot.installed().is_none(), "the slot is empty again");
    assert!(
        !slot.clear_if(&later),
        "an empty slot has nothing to take back"
    );
}

/// An owner key of the session kind names a session, as a session target
/// does: a host that delivers wakes to sessions delivers both. Every other
/// owner key that is not a mob member's stays outside what such a host says
/// it delivers.
#[test]
fn an_owner_key_of_the_session_kind_is_a_session_recipient() {
    let session_id = meerkat_core::SessionId::new();
    let session_key = WorkOwnerKey::session(session_id.to_string()).expect("session owner key");
    assert_eq!(
        WorkWaitWakeTargetKind::of_owner_key(&session_key),
        WorkWaitWakeTargetKind::Session
    );
    assert_eq!(
        WorkWaitWakeTargetKind::of_target(&GoalAttentionTarget::Owner {
            owner_key: session_key.clone(),
        }),
        WorkWaitWakeTargetKind::Session
    );
    assert_eq!(
        WorkWaitWakeTargetKind::of_recipient(&WorkWaitWakeRecipient::Owner {
            owner_key: session_key,
        }),
        WorkWaitWakeTargetKind::Session
    );
    for other in [
        WorkOwnerKey::label("waiting-worker").expect("label key"),
        WorkOwnerKey::principal("somebody").expect("principal key"),
        WorkOwnerKey::agent("an-agent-outside-any-mob").expect("agent key"),
        WorkOwnerKey::mob("crew").expect("mob key"),
    ] {
        assert_eq!(
            WorkWaitWakeTargetKind::of_owner_key(&other),
            WorkWaitWakeTargetKind::OtherOwner,
            "{other:?}"
        );
    }
    assert_eq!(
        WorkWaitWakeTargetKind::of_owner_key(
            &WorkOwnerKey::mob_agent("crew", "scout").expect("member key")
        ),
        WorkWaitWakeTargetKind::MobAgentOwner
    );
}

/// The lines a row's code logs, each as its level and its fields.
#[derive(Clone, Default)]
struct CapturedLines(Arc<Mutex<Vec<String>>>);

impl CapturedLines {
    fn with(&self, needle: &str) -> Vec<String> {
        self.0
            .lock()
            .expect("captured lines")
            .iter()
            .filter(|line| line.contains(needle))
            .cloned()
            .collect()
    }
}

impl tracing::Subscriber for CapturedLines {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                use std::fmt::Write as _;
                let _ = write!(self.0, " {}={value:?}", field.name());
            }
        }
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        self.0.lock().expect("captured lines").push(format!(
            "{}{}",
            event.metadata().level(),
            fields.0
        ));
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The wait column and the waiting flag of one wait row, as the file holds
/// them.
fn wait_row(path: &std::path::Path, wait_id: &WorkWaitId) -> (String, i64) {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open the file to inspect it")
        .query_row(
            "SELECT wait_json, waiting FROM workgraph_waits WHERE wait_id = ?1",
            [wait_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the wait row")
}

/// A wait row this code cannot read (one a later release wrote, for one)
/// fails no update of its item. An update that leaves the item open passes
/// over the row without a line. The update that closes the item ends the
/// waits that read,
/// tells the timer, and passes over the row that does not: the row is left
/// stored as it is, neither ended nor woken, the store says so in one line
/// that names the item and the row's key and nothing of the row's content,
/// and the store-wide sweep still reports the row as it reported it before.
#[tokio::test]
async fn a_wait_row_that_does_not_read_fails_no_update_of_its_item() {
    const A_LATER_SHAPE: &str = r#"{"written_by":"a later release","shape":2}"#;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let service = scoped(&store, "realm-a", "default");
    let host = WorkWaitHost::new(Arc::clone(&store));
    let timer = RecordingTimer::install(&store);
    let now = Utc::now();
    let item = open_item(&service, "report two wait for").await;
    let item_id = item["id"].as_str().expect("the item's id").to_string();
    let good = open_wait(&service, &item, now + Duration::hours(1)).await;
    let unread = open_wait(&service, &item, now + Duration::hours(2)).await;
    rusqlite::Connection::open(&path)
        .expect("open the file to rewrite one row")
        .execute(
            "UPDATE workgraph_waits SET wait_json = ?1 WHERE wait_id = ?2",
            [A_LATER_SHAPE, unread.wait_id.as_str()],
        )
        .expect("rewrite one wait row");
    let row_before = wait_row(&path, &unread.wait_id);
    assert_eq!(row_before, (A_LATER_SHAPE.to_string(), 1));

    let lines = CapturedLines::default();
    // Keep callsite registration interested even if another test thread
    // without a subscriber reaches the warning first.
    let _callsite_anchor = tracing::Dispatch::new(CapturedLines::default());
    let capturing = tracing::subscriber::set_default(lines.clone());

    // An update that leaves the item open: it ends no wait, and the row
    // that does not read is passed over without a line.
    let renamed = tool(
        &service,
        "workgraph_update",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "title": "report two wait for, renamed",
        }),
    )
    .await["item"]
        .clone();
    assert_eq!(
        timer.told(),
        0,
        "an update that closes nothing tells nobody"
    );
    assert_eq!(stored(&store, &good).await.status, WorkWaitStatus::Waiting);
    assert_eq!(wait_row(&path, &unread.wait_id), row_before);
    assert!(
        lines.with(unread.wait_id.as_str()).is_empty(),
        "an update that leaves the item open logs nothing about a wait row: {:?}",
        lines.with(unread.wait_id.as_str())
    );

    // The close: the wait that reads is ended and the timer told; the row
    // that does not read is passed over and left as it is.
    close_item(&service, &renamed).await;
    assert_eq!(timer.told(), 1, "the close tells the timer once");
    assert!(
        matches!(
            stored(&store, &good).await.status,
            WorkWaitStatus::Satisfied { .. }
        ),
        "the wait that reads is ended by the close"
    );
    assert_eq!(
        wait_row(&path, &unread.wait_id),
        row_before,
        "the row that does not read is stored as it was, still waiting"
    );
    let told = lines.with(unread.wait_id.as_str());
    assert_eq!(told.len(), 1, "one line for the row passed over: {told:?}");
    assert!(
        told[0].contains(&item_id),
        "the line names the item: {told:?}"
    );
    assert!(
        !told[0].contains("a later release") && !told[0].contains("written_by"),
        "the line holds nothing of the row's content: {told:?}"
    );
    drop(capturing);

    // The store-wide sweep reports the row under its key, as it reports any
    // wait row that does not read.
    let sweep = host
        .observe_due(now + Duration::hours(3), 8)
        .await
        .expect("the sweep");
    assert_eq!(sweep.failures.len(), 1, "{:?}", sweep.failures);
    assert_eq!(
        (
            sweep.failures[0].realm_id.as_str(),
            sweep.failures[0].wait_id.as_str()
        ),
        (unread.realm_id.as_str(), unread.wait_id.as_str())
    );
    // The sweep says the row could not be read, which asks the host task for
    // no further pass: nothing a sweep does mends a row that does not decode.
    assert_eq!(
        sweep.failures[0].cause,
        meerkat_workgraph::WorkWaitSweepFailureCause::RowUnreadable
    );
    assert_eq!(wait_row(&path, &unread.wait_id), row_before);
}

/// A store write that names an item's targets and makes the item terminal
/// ends the waits on it, as a close does: the wait step stands in the item
/// row update the target verbs run, on both stores. The service has no verb
/// that closes an item and names a target in one request, so the row makes
/// the store's own write.
#[tokio::test]
async fn a_write_that_names_targets_and_makes_the_item_terminal_ends_its_waits() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    for store in [memory_store(), sqlite_store(&path)] {
        let kind = store.kind();
        let service = scoped(&store, "realm-a", "default");
        let host = WorkWaitHost::new(Arc::clone(&store));
        let timer = RecordingTimer::install(&store);
        let now = Utc::now();
        let waited = open_item(&service, "report somebody waits for").await;
        let wait = open_wait(&service, &waited, now + Duration::hours(1)).await;
        let id: meerkat_workgraph::WorkItemId =
            serde_json::from_value(waited["id"].clone()).expect("the item's id");
        let item = service
            .get(None, None, id.clone())
            .await
            .expect("the item as stored");
        let expected_revision = item.revision;

        let (closed, event) = meerkat_workgraph::WorkGraphMachine::close_item(
            item,
            meerkat_workgraph::CloseWorkItemRequest {
                id,
                realm_id: None,
                namespace: None,
                expected_revision,
                status: meerkat_workgraph::WorkStatus::Completed,
            },
            store.get_store_time_utc().await.expect("the store's time"),
        )
        .expect("the machine closes the item");
        let (closed, targets) = store
            .update_item_with_targets_cas(
                closed,
                expected_revision,
                event,
                meerkat_workgraph::WorkItemTargetsUpdate::with_finish_by(
                    meerkat_workgraph::WorkFinishByUpdate::Set(now + Duration::days(1)),
                ),
            )
            .await
            .unwrap_or_else(|error| panic!("{kind}: the write that names targets: {error:?}"));
        assert_eq!(
            closed.status,
            meerkat_workgraph::WorkStatus::Completed,
            "{kind}: the write closed the item"
        );
        assert!(!targets.is_none(), "{kind}: the write set the target");

        assert_eq!(
            timer.told(),
            1,
            "{kind}: the write that closes the waited item tells the timer once"
        );
        assert!(
            matches!(
                stored(&store, &wait).await.status,
                WorkWaitStatus::Satisfied { .. }
            ),
            "{kind}: the wait is ended by the write"
        );
        let owed = host.owed_wakes(None, 8).await.expect("owed wakes");
        assert_eq!(owed.wakes.len(), 1, "{kind}: {:?}", owed.wakes);
        assert_eq!(owed.wakes[0].wake.wait_id, wait.wait_id);
        assert_eq!(owed.wakes[0].wake.reason, WorkWaitWakeReason::ConditionMet);
    }
}

/// A close that ends a wait and whose commit call fails still tells the
/// timer: whether such a write was committed is not known, a notice that
/// finds nothing costs the wait host one pass, and a missing notice after a
/// committed close would delay the wake until the next pass.
///
/// The failure is made by SQLite itself and with nothing in the store's
/// code: a deferred foreign key that every later update of an item row
/// violates is checked at the commit call and nowhere before it. This kind of
/// failure commits nothing, so the wait still waits afterwards; the other
/// kind (committed, and the call answers a failure) cannot be made here.
#[tokio::test]
async fn a_close_whose_commit_call_fails_still_tells_the_timer_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = sqlite_store(&path);
    let service = scoped(&store, "realm-a", "default");
    let timer = RecordingTimer::install(&store);
    let now = Utc::now();
    let waited = open_item(&service, "report somebody waits for").await;
    let wait = open_wait(&service, &waited, now + Duration::hours(1)).await;
    let id: meerkat_workgraph::WorkItemId =
        serde_json::from_value(waited["id"].clone()).expect("the item's id");
    let expected_revision = waited["revision"].as_u64().expect("the item's revision");

    rusqlite::Connection::open(&path)
        .expect("open the file to make its commit calls fail")
        .execute_batch(
            "CREATE TABLE row_commit_parent (id INTEGER PRIMARY KEY);
             CREATE TABLE row_commit_child (
                 parent INTEGER NOT NULL REFERENCES row_commit_parent (id)
                     DEFERRABLE INITIALLY DEFERRED
             );
             CREATE TRIGGER row_commit_refused AFTER UPDATE ON workgraph_items
             BEGIN
                 INSERT INTO row_commit_child (parent) VALUES (1);
             END;",
        )
        .expect("install the refusal of commit calls");

    let refused = service
        .close(meerkat_workgraph::CloseWorkItemRequest {
            id: id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision,
            status: meerkat_workgraph::WorkStatus::Completed,
        })
        .await;
    assert!(
        matches!(refused, Err(meerkat_workgraph::WorkGraphError::Store(_))),
        "the close whose commit call failed answers the store's failure: {refused:?}"
    );
    assert_eq!(
        timer.told(),
        1,
        "a close that ended a wait and whose commit is not known tells the timer once"
    );

    // What this kind of failure leaves: nothing was committed.
    assert_eq!(stored(&store, &wait).await.status, WorkWaitStatus::Waiting);
    let item = service.get(None, None, id).await.expect("the item");
    assert_eq!(item.revision, expected_revision, "the item was not moved");
}
