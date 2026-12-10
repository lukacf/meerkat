//! Consumer contract for a wait on a work item's close with a deadline.
//!
//! An agent asks, through `workgraph_wait`, to be told when an item closes,
//! and names a deadline. WorkGraph owns the wait: it records who waits, for
//! what, and until when, and it alone decides how the wait ends. It owns no
//! timer. A trusted host (the schedule's deadline occurrence) reports that the
//! deadline has passed through `observe_wait_deadline`, the same kind of seam
//! as the lease and readiness observations, and WorkGraph answers with the
//! wakes the host must deliver.
//!
//! The contract of the timeout:
//! - the deadline passing while the item is still open ends the wait as timed
//!   out and names exactly two wakes, one for the waiter and one for the
//!   item's owner;
//! - that happens once: observing the same deadline again names no wake;
//! - a close that came first ends the wait as satisfied, and the deadline
//!   passing afterwards names no wake for anybody.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    MemoryWorkGraphStore, ObserveWaitDeadlineRequest, RecordWaitWakeDeliveredRequest,
    WorkGraphService, WorkGraphStore, WorkNamespace, WorkWaitTimer, WorkWaitTimerArmed,
    WorkWaitTimerError, WorkWaitTimerRequest, WorkWaitWakeDelivery,
    handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};

/// The timer of a host that arms every deadline and does nothing else. A
/// wait is opened through the tool only where a host has lent a timer, and
/// these rows play the host themselves: they report the deadline through
/// `observe_wait_deadline`.
struct ArmingTimer;

#[async_trait::async_trait]
impl WorkWaitTimer for ArmingTimer {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        Ok(WorkWaitTimerArmed::new(
            format!("deadline-of-{}", request.wait_id),
            WorkWaitWakeDelivery::OwedOnly,
            Vec::new(),
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// `store` as a host serves it: with the host's timer installed.
fn hosted<S: WorkGraphStore + 'static>(store: S) -> Arc<dyn WorkGraphStore> {
    store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(Arc::new(ArmingTimer));
    Arc::new(store)
}

fn service() -> WorkGraphService {
    WorkGraphService::with_scope(
        hosted(MemoryWorkGraphStore::new()),
        "wait-realm",
        WorkNamespace::default(),
    )
}

async fn call(service: &WorkGraphService, name: &str, args: Value) -> Value {
    handle_unscoped_workgraph_tools_call(service, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} through the tool surface: {error:?}"))
}

fn owner_key() -> Value {
    json!({ "kind": "label", "id": "owning-worker" })
}

fn waiter() -> Value {
    json!({ "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } })
}

/// An item that `owning-worker` has claimed and is working on.
async fn claimed_item(service: &WorkGraphService, title: &str) -> Value {
    let created =
        call(service, "workgraph_create", json!({ "title": title })).await["item"].clone();
    call(
        service,
        "workgraph_claim",
        json!({
            "id": created["id"],
            "expected_revision": created["revision"],
            "owner": { "key": owner_key() },
        }),
    )
    .await["item"]
        .clone()
}

/// `waiting-worker` waits for the item's close until `deadline_at`.
async fn wait_for_close(service: &WorkGraphService, item: &Value, deadline_at: &str) -> Value {
    let wait = call(
        service,
        "workgraph_wait",
        json!({
            "id": item["id"],
            "until": "closed",
            "deadline_at": deadline_at,
            "waiter": waiter(),
        }),
    )
    .await["wait"]
        .clone();
    assert_eq!(wait["status"]["state"], "waiting", "{wait}");
    assert_eq!(wait["item_id"], item["id"], "{wait}");
    assert!(
        wait["wait_id"].as_str().is_some_and(|id| !id.is_empty()),
        "{wait}"
    );
    wait
}

/// The trusted host reports that it is `observed_at`; the answer is the wait
/// as WorkGraph now holds it and the wakes the host must deliver.
async fn observe_deadline(service: &WorkGraphService, wait: &Value, observed_at: &str) -> Value {
    let request: ObserveWaitDeadlineRequest = serde_json::from_value(json!({
        "wait_id": wait["wait_id"],
        "observed_at": observed_at,
    }))
    .expect("observation request");
    let observation = service
        .observe_wait_deadline(request)
        .await
        .expect("the host's deadline observation");
    serde_json::to_value(observation).expect("observation as JSON")
}

fn wakes(observation: &Value) -> &Vec<Value> {
    observation["wakes"]
        .as_array()
        .expect("an observation always lists its wakes")
}

fn wakes_for<'a>(observation: &'a Value, recipient: &str) -> Vec<&'a Value> {
    wakes(observation)
        .iter()
        .filter(|wake| wake["recipient"]["kind"] == recipient)
        .collect()
}

#[tokio::test]
async fn a_passed_deadline_wakes_the_waiter_and_the_owner_once_each() {
    let service = service();
    let item = claimed_item(&service, "report due before the deadline").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = wait_for_close(&service, &item, &deadline.to_rfc3339()).await;

    // Before the deadline nothing is due: the wait stays open, nobody is woken.
    let early = observe_deadline(
        &service,
        &wait,
        &(deadline - Duration::seconds(1)).to_rfc3339(),
    )
    .await;
    assert_eq!(early["wait"]["status"]["state"], "waiting", "{early}");
    assert!(wakes(&early).is_empty(), "{early}");

    // The deadline passes with the item still open.
    let after = (deadline + Duration::seconds(1)).to_rfc3339();
    let first = observe_deadline(&service, &wait, &after).await;
    assert_eq!(first["wait"]["status"]["state"], "timed_out", "{first}");
    assert_eq!(wakes(&first).len(), 2, "{first}");
    let to_waiter = wakes_for(&first, "waiter");
    let to_owner = wakes_for(&first, "owner");
    assert_eq!(to_waiter.len(), 1, "one wake for the waiter: {first}");
    assert_eq!(to_owner.len(), 1, "one wake for the owner: {first}");
    assert_eq!(to_waiter[0]["recipient"]["target"], waiter(), "{first}");
    assert_eq!(
        to_owner[0]["recipient"]["owner_key"],
        owner_key(),
        "{first}"
    );
    for wake in wakes(&first) {
        assert_eq!(wake["reason"], "deadline_passed", "{first}");
        assert_eq!(wake["wait_id"], wait["wait_id"], "{first}");
        assert_eq!(wake["item_id"], item["id"], "{first}");
    }
    assert_ne!(
        to_waiter[0]["wake_key"], to_owner[0]["wake_key"],
        "each wake has its own delivery key: {first}"
    );

    // Once: the same observation again, and a later one, wake nobody.
    for observed_at in [after, (deadline + Duration::hours(2)).to_rfc3339()] {
        let again = observe_deadline(&service, &wait, &observed_at).await;
        assert_eq!(again["wait"]["status"]["state"], "timed_out", "{again}");
        assert!(wakes(&again).is_empty(), "{again}");
    }

    // The timeout did not close the item or take it from its owner.
    let current = call(&service, "workgraph_get", json!({ "id": item["id"] })).await;
    assert_eq!(current["item"]["status"], item["status"], "{current}");
    assert_eq!(current["item"]["owner"]["key"], owner_key(), "{current}");
}

#[tokio::test]
async fn a_close_before_the_deadline_leaves_the_timeout_with_nobody_to_wake() {
    let service = service();
    let item = claimed_item(&service, "report closed in time").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = wait_for_close(&service, &item, &deadline.to_rfc3339()).await;

    call(
        &service,
        "workgraph_close",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "status": "completed",
        }),
    )
    .await;

    // The deadline passes after the close: the wait already ended, satisfied.
    for observed_at in [
        (deadline + Duration::seconds(1)).to_rfc3339(),
        (deadline + Duration::hours(2)).to_rfc3339(),
    ] {
        let observation = observe_deadline(&service, &wait, &observed_at).await;
        assert_eq!(
            observation["wait"]["status"]["state"], "satisfied",
            "{observation}"
        );
        assert!(wakes(&observation).is_empty(), "{observation}");
    }
}

/// The wakes WorkGraph still owes in this namespace, as a host that has just
/// started reads them: from the store, not from an observation's answer.
async fn undelivered(service: &WorkGraphService) -> Vec<Value> {
    let wakes = service
        .undelivered_wait_wakes(None, None, 16)
        .await
        .expect("the host's read of owed wakes");
    serde_json::to_value(wakes)
        .expect("wakes as JSON")
        .as_array()
        .expect("a list of wakes")
        .clone()
}

/// The host reports one wake delivered; the answer is what that report found.
async fn report_delivered(service: &WorkGraphService, wait: &Value, recipient: &str) -> Value {
    let request: RecordWaitWakeDeliveredRequest = serde_json::from_value(json!({
        "wait_id": wait["wait_id"],
        "recipient": recipient,
    }))
    .expect("delivery report");
    let outcome = service
        .record_wait_wake_delivered(request)
        .await
        .expect("the host's delivery report");
    serde_json::to_value(outcome).expect("outcome as JSON")
}

#[tokio::test]
async fn a_close_wakes_the_waiter_once() {
    let service = service();
    let item = claimed_item(&service, "report the waiter is waiting for").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = wait_for_close(&service, &item, &deadline.to_rfc3339()).await;
    assert!(
        undelivered(&service).await.is_empty(),
        "an open wait owes nobody a wake"
    );

    call(
        &service,
        "workgraph_close",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "status": "completed",
        }),
    )
    .await;

    // The close itself ended the wait and owes the waiter, and only the
    // waiter, one wake.
    let owed = undelivered(&service).await;
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0]["recipient"]["kind"], "waiter", "{owed:?}");
    assert_eq!(owed[0]["recipient"]["target"], waiter(), "{owed:?}");
    assert_eq!(owed[0]["reason"], "condition_met", "{owed:?}");
    assert_eq!(owed[0]["wait_id"], wait["wait_id"], "{owed:?}");
    assert_eq!(owed[0]["item_id"], item["id"], "{owed:?}");

    // Delivered once: the report is recorded, the wake is no longer owed, and
    // a second report and a report for the owner change nothing.
    assert_eq!(
        report_delivered(&service, &wait, "waiter").await,
        "recorded"
    );
    assert!(undelivered(&service).await.is_empty());
    assert_eq!(
        report_delivered(&service, &wait, "waiter").await,
        "already_delivered"
    );
    assert_eq!(report_delivered(&service, &wait, "owner").await, "not_owed");

    // The deadline passing afterwards owes nothing more.
    let late = observe_deadline(
        &service,
        &wait,
        &(deadline + Duration::seconds(1)).to_rfc3339(),
    )
    .await;
    assert_eq!(late["outcome"], "already_ended", "{late}");
    assert!(wakes(&late).is_empty(), "{late}");
    assert!(undelivered(&service).await.is_empty());
}

#[tokio::test]
async fn a_deadline_with_no_owner_wakes_the_waiter_alone_and_says_so() {
    let service = service();
    let item = call(
        &service,
        "workgraph_create",
        json!({ "title": "report nobody has taken" }),
    )
    .await["item"]
        .clone();
    let deadline = Utc::now() + Duration::hours(1);
    let wait = wait_for_close(&service, &item, &deadline.to_rfc3339()).await;

    let after = (deadline + Duration::seconds(1)).to_rfc3339();
    let first = observe_deadline(&service, &wait, &after).await;
    assert_eq!(first["outcome"], "timed_out_no_owner", "{first}");
    assert_eq!(first["wait"]["status"]["state"], "timed_out", "{first}");
    assert!(
        first["wait"]["status"]["owner"].is_null(),
        "the timeout records that nobody held the item: {first}"
    );
    assert_eq!(wakes(&first).len(), 1, "{first}");
    assert_eq!(wakes_for(&first, "waiter").len(), 1, "{first}");
    assert_eq!(wakes(&first)[0]["reason"], "deadline_passed", "{first}");

    let owed = undelivered(&service).await;
    assert_eq!(owed, *wakes(&first), "the owed wake is the observation's");

    let again = observe_deadline(&service, &wait, &after).await;
    assert_eq!(again["outcome"], "already_ended", "{again}");
    assert!(wakes(&again).is_empty(), "{again}");
    assert_eq!(report_delivered(&service, &wait, "owner").await, "not_owed");
}

#[tokio::test]
async fn a_timeout_stays_owed_until_each_wake_is_reported_delivered() {
    let service = service();
    let item = claimed_item(&service, "report that ran late").await;
    let deadline = Utc::now() + Duration::hours(1);
    let wait = wait_for_close(&service, &item, &deadline.to_rfc3339()).await;

    let first = observe_deadline(
        &service,
        &wait,
        &(deadline + Duration::seconds(1)).to_rfc3339(),
    )
    .await;
    assert_eq!(first["outcome"], "timed_out", "{first}");
    assert_eq!(
        first["wait"]["status"]["owner"],
        owner_key(),
        "the timeout records who held the item: {first}"
    );

    // A host that stopped after the observation and before any delivery
    // reads the same two wakes again, under the same keys.
    let owed = undelivered(&service).await;
    assert_eq!(owed, *wakes(&first), "{owed:?}");
    assert_eq!(
        undelivered(&service).await,
        owed,
        "reading owes nothing new"
    );

    assert_eq!(
        report_delivered(&service, &wait, "waiter").await,
        "recorded"
    );
    let owed = undelivered(&service).await;
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0]["recipient"]["kind"], "owner", "{owed:?}");

    assert_eq!(report_delivered(&service, &wait, "owner").await, "recorded");
    assert!(undelivered(&service).await.is_empty());
    assert_eq!(
        report_delivered(&service, &wait, "owner").await,
        "already_delivered"
    );

    // A close after the timeout succeeds and owes no further wake.
    call(
        &service,
        "workgraph_close",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "status": "completed",
        }),
    )
    .await;
    assert!(undelivered(&service).await.is_empty());
}

#[tokio::test]
async fn a_wait_is_refused_on_a_closed_item_and_with_a_deadline_that_has_passed() {
    let service = service();
    let item = claimed_item(&service, "report already done").await;
    let past = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_wait",
        &json!({
            "id": item["id"],
            "until": "closed",
            "deadline_at": (Utc::now() - Duration::hours(1)).to_rfc3339(),
            "waiter": waiter(),
        }),
    )
    .await
    .expect_err("a deadline that has passed");
    assert!(format!("{past:?}").contains("deadline_at"), "{past:?}");

    call(
        &service,
        "workgraph_close",
        json!({
            "id": item["id"],
            "expected_revision": item["revision"],
            "status": "completed",
        }),
    )
    .await;
    let closed = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_wait",
        &json!({
            "id": item["id"],
            "until": "closed",
            "deadline_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
            "waiter": waiter(),
        }),
    )
    .await
    .expect_err("a wait on a closed item");
    assert!(
        format!("{closed:?}").contains("already closed"),
        "{closed:?}"
    );
    assert!(undelivered(&service).await.is_empty());
}

/// A service over the SQLite store in `path`, opened as a process opens it
/// at start: every call builds a new store over the same file.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_service(path: &std::path::Path) -> WorkGraphService {
    WorkGraphService::with_scope(
        hosted(meerkat_workgraph::SqliteWorkGraphStore::open(path).expect("open the store")),
        "wait-realm",
        WorkNamespace::default(),
    )
}

/// The same contract over the durable store, across process restarts: a wait
/// and the wakes it owes are read from the file, so a host that stops after
/// the timeout, or after one of its two deliveries, starts again with exactly
/// what is still owed, and a close ends a wait in its own commit there too.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_wait_and_its_owed_wakes_survive_a_restart_of_the_durable_store() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let deadline = Utc::now() + Duration::hours(1);
    let after = (deadline + Duration::seconds(1)).to_rfc3339();

    let service = sqlite_service(&path);
    let late = claimed_item(&service, "report that runs late").await;
    let late_wait = wait_for_close(&service, &late, &deadline.to_rfc3339()).await;
    let done = claimed_item(&service, "report that is closed in time").await;
    let done_wait = wait_for_close(&service, &done, &deadline.to_rfc3339()).await;
    drop(service);

    // Restart. The close of one item ends its wait and owes its waiter.
    let service = sqlite_service(&path);
    call(
        &service,
        "workgraph_close",
        json!({
            "id": done["id"],
            "expected_revision": done["revision"],
            "status": "completed",
        }),
    )
    .await;
    // The deadline passes for the other.
    let timed_out = observe_deadline(&service, &late_wait, &after).await;
    assert_eq!(timed_out["outcome"], "timed_out", "{timed_out}");
    assert_eq!(wakes(&timed_out).len(), 2, "{timed_out}");
    drop(service);

    // Restart before any delivery: all three wakes are still owed, the
    // timeout's two under the keys the observation named.
    let service = sqlite_service(&path);
    let owed = undelivered(&service).await;
    assert_eq!(owed.len(), 3, "{owed:?}");
    for wake in wakes(&timed_out) {
        assert!(owed.contains(wake), "{wake} is still owed: {owed:?}");
    }
    let from_close: Vec<&Value> = owed
        .iter()
        .filter(|wake| wake["wait_id"] == done_wait["wait_id"])
        .collect();
    assert_eq!(from_close.len(), 1, "{owed:?}");
    assert_eq!(from_close[0]["reason"], "condition_met", "{owed:?}");
    assert_eq!(from_close[0]["recipient"]["kind"], "waiter", "{owed:?}");

    assert_eq!(
        report_delivered(&service, &late_wait, "waiter").await,
        "recorded"
    );
    assert_eq!(
        report_delivered(&service, &done_wait, "waiter").await,
        "recorded"
    );
    drop(service);

    // Restart after two of the three deliveries: only the owner's is owed,
    // and neither a repeated report nor a repeated observation owes more.
    let service = sqlite_service(&path);
    let owed = undelivered(&service).await;
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(owed[0]["recipient"]["kind"], "owner", "{owed:?}");
    assert_eq!(owed[0]["wait_id"], late_wait["wait_id"], "{owed:?}");
    assert_eq!(
        report_delivered(&service, &late_wait, "waiter").await,
        "already_delivered"
    );
    let again = observe_deadline(&service, &late_wait, &after).await;
    assert_eq!(again["outcome"], "already_ended", "{again}");
    assert!(wakes(&again).is_empty(), "{again}");
    assert_eq!(
        report_delivered(&service, &late_wait, "owner").await,
        "recorded"
    );
    assert!(undelivered(&service).await.is_empty());
}

/// The WorkGraph domain's version in a released store's file. Waits are not
/// a migration of that domain: a build that knows waits must leave it here,
/// or an earlier release could no longer read the file.
#[cfg(not(target_arch = "wasm32"))]
const RELEASED_WORKGRAPH_VERSION: i64 = 4;

#[cfg(not(target_arch = "wasm32"))]
fn inspect(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open the file to inspect it")
}

/// The file's schema ledger: every domain stamped there and its version, by
/// domain name.
#[cfg(not(target_arch = "wasm32"))]
fn ledger(path: &std::path::Path) -> Vec<(String, i64)> {
    let conn = inspect(path);
    let mut stmt = conn
        .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
        .expect("ledger query");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("ledger rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("ledger row")
}

/// The names of the catalog objects in the file that belong to the wait
/// table: the table itself and its indexes.
#[cfg(not(target_arch = "wasm32"))]
fn wait_objects(path: &std::path::Path) -> Vec<String> {
    let conn = inspect(path);
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_schema
              WHERE name = 'workgraph_waits' OR tbl_name = 'workgraph_waits'
              ORDER BY name",
        )
        .expect("catalog query");
    stmt.query_map([], |row| row.get(0))
        .expect("catalog rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("catalog row")
}

/// One wait as its row in the file holds it: whether it still waits, and how
/// many wakes it owes.
#[cfg(not(target_arch = "wasm32"))]
fn wait_row(path: &std::path::Path, wait: &Value) -> (bool, i64) {
    inspect(path)
        .query_row(
            "SELECT waiting, undelivered_wakes FROM workgraph_waits WHERE wait_id = ?1",
            [wait["wait_id"].as_str().expect("wait id")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("the wait's row")
}

#[cfg(not(target_arch = "wasm32"))]
async fn close_completed(service: &WorkGraphService, item: &Value) {
    call(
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

/// A host that has just started observes, at `observed_at`, every wait still
/// waiting in this namespace; the answer is the observations that ended one.
#[cfg(not(target_arch = "wasm32"))]
async fn observe_waiting(
    service: &WorkGraphService,
    observed_at: chrono::DateTime<Utc>,
) -> Vec<Value> {
    let ended = service
        .observe_waiting_waits(None, None, observed_at, 16)
        .await
        .expect("the starting host's observation of waiting waits");
    serde_json::to_value(ended)
        .expect("observations as JSON")
        .as_array()
        .expect("a list of observations")
        .clone()
}

/// A store that is used without waits stays at the released schema: creating,
/// claiming and closing items, reopening the store, reading what waits owe,
/// observing waiting waits, and a wait that is refused all leave the file
/// with the WorkGraph domain at its released version, no other domain, and
/// no wait table.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_store_that_never_opened_a_wait_keeps_the_released_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let released = vec![("workgraph".to_string(), RELEASED_WORKGRAPH_VERSION)];

    let service = sqlite_service(&path);
    let closed = claimed_item(&service, "report nobody waits for").await;
    close_completed(&service, &closed).await;
    claimed_item(&service, "report still in work").await;
    drop(service);

    let service = sqlite_service(&path);
    assert_eq!(ledger(&path), released);
    assert!(wait_objects(&path).is_empty(), "{:?}", wait_objects(&path));

    // The read seams answer that nothing waits and nothing is owed.
    assert!(undelivered(&service).await.is_empty());
    assert!(observe_waiting(&service, Utc::now()).await.is_empty());

    // A wait that is refused opened nothing, in the file either.
    let refused = handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_wait",
        &json!({
            "id": closed["id"],
            "until": "closed",
            "deadline_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
            "waiter": waiter(),
        }),
    )
    .await
    .expect_err("a wait on a closed item");
    assert!(
        format!("{refused:?}").contains("already closed"),
        "{refused:?}"
    );

    assert_eq!(ledger(&path), released);
    assert!(wait_objects(&path).is_empty(), "{:?}", wait_objects(&path));
}

/// The first wait adds the waits' own schema domain to the file, with the
/// wait table, and does not touch the WorkGraph domain; later waits and a
/// restart add nothing more.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn the_first_wait_adds_its_own_domain_and_leaves_the_workgraph_domain_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let deadline = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let with_waits = vec![
        ("workgraph".to_string(), RELEASED_WORKGRAPH_VERSION),
        ("workgraph-waits".to_string(), 1),
    ];

    let service = sqlite_service(&path);
    let item = claimed_item(&service, "report somebody waits for").await;
    assert_eq!(
        ledger(&path),
        vec![("workgraph".to_string(), RELEASED_WORKGRAPH_VERSION)],
        "before the first wait"
    );

    let wait = wait_for_close(&service, &item, &deadline).await;
    assert_eq!(ledger(&path), with_waits, "after the first wait");
    assert_eq!(
        wait_objects(&path),
        [
            "idx_workgraph_waits_due",
            "idx_workgraph_waits_item_waiting",
            "idx_workgraph_waits_owed",
            "idx_workgraph_waits_undelivered",
            "sqlite_autoindex_workgraph_waits_1",
            "workgraph_waits",
        ]
    );
    assert_eq!(wait_row(&path, &wait), (true, 0));
    drop(service);

    let service = sqlite_service(&path);
    let other = claimed_item(&service, "another report somebody waits for").await;
    wait_for_close(&service, &other, &deadline).await;
    assert_eq!(
        ledger(&path),
        with_waits,
        "after a restart and a second wait"
    );
}

/// Take the waits' domain out of the file's ledger, as the file looks to a
/// release that does not know the domain; the answer is the version to put
/// back.
#[cfg(not(target_arch = "wasm32"))]
fn hide_wait_domain(path: &std::path::Path) -> i64 {
    let conn = rusqlite::Connection::open(path).expect("open the file");
    let version = conn
        .query_row(
            "SELECT version FROM meerkat_schema WHERE domain = 'workgraph-waits'",
            [],
            |row| row.get(0),
        )
        .expect("the first wait stamped the waits' own domain");
    let removed = conn
        .execute(
            "DELETE FROM meerkat_schema WHERE domain = 'workgraph-waits'",
            [],
        )
        .expect("hide the domain");
    assert_eq!(removed, 1);
    version
}

#[cfg(not(target_arch = "wasm32"))]
fn show_wait_domain(path: &std::path::Path, version: i64) {
    let conn = rusqlite::Connection::open(path).expect("open the file");
    conn.execute(
        "INSERT INTO meerkat_schema (domain, version) VALUES ('workgraph-waits', ?1)",
        [version],
    )
    .expect("put the domain back");
}

/// A wait can be left pending by a host of an earlier release: that release
/// does not know the waits' domain, so its close of the item ends no wait.
/// When this release starts on the file, its observation of the waits still
/// waiting takes the wait up: the item is closed, so the wait ends satisfied
/// and owes its waiter one wake, once.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_wait_left_pending_under_an_earlier_host_is_taken_up_when_this_release_starts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let deadline = (Utc::now() + Duration::hours(1)).to_rfc3339();

    let service = sqlite_service(&path);
    let closed = claimed_item(&service, "report closed under the earlier host").await;
    let closed_wait = wait_for_close(&service, &closed, &deadline).await;
    let open = claimed_item(&service, "report still in work").await;
    let open_wait = wait_for_close(&service, &open, &deadline).await;
    drop(service);

    // The earlier host: the file's ledger names no wait domain to it, and it
    // closes the item.
    let version = hide_wait_domain(&path);
    let earlier = sqlite_service(&path);
    close_completed(&earlier, &closed).await;
    drop(earlier);
    show_wait_domain(&path, version);

    // Its close ended no wait: both still wait and nothing is owed.
    assert_eq!(wait_row(&path, &closed_wait), (true, 0));
    assert_eq!(wait_row(&path, &open_wait), (true, 0));
    let service = sqlite_service(&path);
    assert!(undelivered(&service).await.is_empty());

    // This release starts: the wait on the closed item ends satisfied and
    // owes its waiter; the wait on the open item, not yet due, goes on.
    let ended = observe_waiting(&service, Utc::now()).await;
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0]["outcome"], "satisfied", "{ended:?}");
    assert_eq!(
        ended[0]["wait"]["wait_id"], closed_wait["wait_id"],
        "{ended:?}"
    );
    assert_eq!(
        ended[0]["wait"]["status"]["state"], "satisfied",
        "{ended:?}"
    );
    let owed = undelivered(&service).await;
    assert_eq!(owed.len(), 1, "{owed:?}");
    assert_eq!(
        owed,
        *wakes(&ended[0]),
        "the owed wake is the observation's"
    );
    assert_eq!(owed[0]["recipient"]["kind"], "waiter", "{owed:?}");
    assert_eq!(owed[0]["recipient"]["target"], waiter(), "{owed:?}");
    assert_eq!(owed[0]["reason"], "condition_met", "{owed:?}");
    assert_eq!(owed[0]["wait_id"], closed_wait["wait_id"], "{owed:?}");
    assert_eq!(wait_row(&path, &open_wait), (true, 0));

    // Once: a second start observes nothing new and owes nothing more.
    drop(service);
    let service = sqlite_service(&path);
    assert!(observe_waiting(&service, Utc::now()).await.is_empty());
    assert_eq!(undelivered(&service).await, owed);
}

/// The sibling case: the deadline of a pending wait passed while no host
/// observed it. The starting host's observation times the wait out and owes
/// the waiter and the item's owner one wake each, once; a wait that is not
/// yet due, on an item still open, is left as it is.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_wait_whose_deadline_passed_under_an_earlier_host_is_timed_out_when_this_release_starts()
{
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let deadline = Utc::now() + Duration::hours(1);

    let service = sqlite_service(&path);
    let late = claimed_item(&service, "report that ran late unobserved").await;
    let late_wait = wait_for_close(&service, &late, &deadline.to_rfc3339()).await;
    let later = claimed_item(&service, "report due much later").await;
    let later_wait = wait_for_close(
        &service,
        &later,
        &(deadline + Duration::hours(24)).to_rfc3339(),
    )
    .await;
    drop(service);

    // This release starts after the first deadline; nothing observed it.
    let service = sqlite_service(&path);
    assert!(undelivered(&service).await.is_empty());
    let started_at = deadline + Duration::seconds(1);
    let ended = observe_waiting(&service, started_at).await;
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0]["outcome"], "timed_out", "{ended:?}");
    assert_eq!(
        ended[0]["wait"]["wait_id"], late_wait["wait_id"],
        "{ended:?}"
    );
    assert_eq!(wakes(&ended[0]).len(), 2, "{ended:?}");
    assert_eq!(wakes_for(&ended[0], "waiter").len(), 1, "{ended:?}");
    assert_eq!(wakes_for(&ended[0], "owner").len(), 1, "{ended:?}");
    for wake in wakes(&ended[0]) {
        assert_eq!(wake["reason"], "deadline_passed", "{ended:?}");
        assert_eq!(wake["item_id"], late["id"], "{ended:?}");
    }
    let owed = undelivered(&service).await;
    assert_eq!(
        owed,
        *wakes(&ended[0]),
        "the owed wakes are the observation's"
    );
    assert_eq!(wait_row(&path, &later_wait), (true, 0));

    // Once: the same start again, and a restart, end nothing more.
    assert!(observe_waiting(&service, started_at).await.is_empty());
    drop(service);
    let service = sqlite_service(&path);
    assert!(observe_waiting(&service, started_at).await.is_empty());
    assert_eq!(undelivered(&service).await, owed);
}
