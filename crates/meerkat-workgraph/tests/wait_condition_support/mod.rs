//! What the rows of a wait for evidence and of a wait on a checklist share:
//! the two stores as a host serves them, typed calls of the service, and
//! reads of what a wait owes.
//!
//! Every row plays the host itself. The timer arms each deadline and counts
//! how often a commit tells it that wakes may be owed; the row reports a
//! deadline through `observe_wait_deadline` at a time it names.

#![allow(dead_code, unused_macros, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Utc};
use meerkat_workgraph::{
    AddEvidenceRequest, ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest,
    LinkWorkItemsRequest, MemoryWorkGraphStore, ObserveWaitDeadlineRequest, OpenWorkWaitRequest,
    UpdateWorkItemRequest, WorkGraphService, WorkGraphStore, WorkItem, WorkNamespace, WorkStatus,
    WorkWait, WorkWaitCondition, WorkWaitDeadlineObservation, WorkWaitOpenError, WorkWaitReceipt,
    WorkWaitStatusRequest, WorkWaitStatusRow, WorkWaitTimer, WorkWaitTimerArmed,
    WorkWaitTimerError, WorkWaitTimerRequest, WorkWaitWake, WorkWaitWakeDelivery,
    WorkWaitWakeReason, WorkWaitWakeRecipientKind,
};
use serde_json::{Value, json};

pub const REALM: &str = "wait-realm";

/// A host's timer that arms every deadline and counts how often it is told
/// that wakes may be owed.
#[derive(Default)]
pub struct CountingTimer {
    told: AtomicUsize,
}

#[async_trait::async_trait]
impl WorkWaitTimer for CountingTimer {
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

    fn wakes_may_be_owed(&self) {
        self.told.fetch_add(1, Ordering::SeqCst);
    }
}

/// One store as a host serves it, and a service over it.
pub struct Fixture {
    /// `memory` or `sqlite`, for a failure's text.
    pub store_kind: &'static str,
    pub store: Arc<dyn WorkGraphStore>,
    pub service: WorkGraphService,
    pub timer: Arc<CountingTimer>,
    /// The file of the SQLite store; `None` for the memory store.
    pub path: Option<PathBuf>,
    _dir: Option<tempfile::TempDir>,
}

fn served(store: Arc<dyn WorkGraphStore>) -> (WorkGraphService, Arc<CountingTimer>) {
    let timer = Arc::new(CountingTimer::default());
    store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(timer.clone());
    let service = WorkGraphService::with_scope(store, REALM, WorkNamespace::default());
    (service, timer)
}

/// The memory store, served.
pub fn memory() -> Fixture {
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let (service, timer) = served(Arc::clone(&store));
    Fixture {
        store_kind: "memory",
        store,
        service,
        timer,
        path: None,
        _dir: None,
    }
}

/// The SQLite store in a file of its own, served.
#[cfg(not(target_arch = "wasm32"))]
pub fn sqlite() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    let (service, timer) = served(Arc::clone(&store));
    Fixture {
        store_kind: "sqlite",
        store,
        service,
        timer,
        path: Some(path),
        _dir: Some(dir),
    }
}

/// A service over the SQLite store in `path`, opened as another process
/// opens it: a new store over the same file, with a timer of its own.
#[cfg(not(target_arch = "wasm32"))]
pub fn sqlite_service(path: &std::path::Path) -> WorkGraphService {
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(path).expect("open the store"));
    served(store).0
}

/// Two test functions for one row, `memory` and `sqlite`, in a module named
/// as the row: `row(fixture)` runs over each store. The target declares this
/// module with `#[macro_use]` and names its rows at its root.
macro_rules! over_both_stores {
    ($($row:ident),+ $(,)?) => {
        $(
            mod $row {
                #[tokio::test]
                async fn memory() {
                    super::$row(super::wait_condition_support::memory()).await;
                }

                #[cfg(not(target_arch = "wasm32"))]
                #[tokio::test]
                async fn sqlite() {
                    super::$row(super::wait_condition_support::sqlite()).await;
                }
            }
        )+
    };
}

/// The file as an earlier host sees it: take the waits' domain out of the
/// ledger; the answer is the version to put back.
#[cfg(not(target_arch = "wasm32"))]
pub fn hide_wait_domain(path: &std::path::Path) -> i64 {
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
pub fn show_wait_domain(path: &std::path::Path, version: i64) {
    let conn = rusqlite::Connection::open(path).expect("open the file");
    conn.execute(
        "INSERT INTO meerkat_schema (domain, version) VALUES ('workgraph-waits', ?1)",
        [version],
    )
    .expect("put the domain back");
}

pub fn waiter() -> Value {
    json!({ "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } })
}

pub fn owner_key(label: &str) -> Value {
    json!({ "kind": "label", "id": label })
}

impl Fixture {
    /// How often a commit told the host's timer that wakes may be owed.
    pub fn told(&self) -> usize {
        self.timer.told.load(Ordering::SeqCst)
    }

    /// A new open item nobody holds.
    pub async fn item(&self, title: &str) -> WorkItem {
        self.item_with(json!({ "title": title })).await
    }

    /// A new item from the members of a create request.
    pub async fn item_with(&self, request: Value) -> WorkItem {
        let request: CreateWorkItemRequest =
            serde_json::from_value(request).expect("create request");
        self.service.create(request).await.expect("create the item")
    }

    /// The item as the store holds it now.
    pub async fn current(&self, item: &WorkItem) -> WorkItem {
        self.service
            .get(None, None, item.id.clone())
            .await
            .expect("read the item")
    }

    /// `label` claims the item.
    pub async fn claim_as(&self, item: &WorkItem, label: &str) -> WorkItem {
        let current = self.current(item).await;
        let request: ClaimWorkItemRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "owner": { "key": owner_key(label) },
        }))
        .expect("claim request");
        self.service.claim(request).await.expect("claim the item")
    }

    /// A new item that `owning-worker` holds.
    pub async fn claimed(&self, title: &str) -> WorkItem {
        let item = self.item(title).await;
        self.claim_as(&item, "owning-worker").await
    }

    /// Append one generic evidence record with `id` to the item.
    pub async fn add_evidence(&self, item: &WorkItem, id: &str) -> WorkItem {
        self.add_evidence_ref(item, json!({ "kind": "note", "id": id }))
            .await
    }

    /// Append one evidence record, given as its JSON, to the item.
    pub async fn add_evidence_ref(&self, item: &WorkItem, evidence: Value) -> WorkItem {
        let request = self.evidence_request(item, evidence).await;
        self.service
            .add_evidence(request)
            .await
            .expect("add the evidence")
    }

    /// The request that appends `evidence` to the item as it stands now.
    pub async fn evidence_request(&self, item: &WorkItem, evidence: Value) -> AddEvidenceRequest {
        let current = self.current(item).await;
        serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "evidence": evidence,
        }))
        .expect("evidence request")
    }

    /// A write of the item that appends no evidence and does not close it:
    /// its title is changed.
    pub async fn rename(&self, item: &WorkItem, title: &str) -> WorkItem {
        let current = self.current(item).await;
        let request: UpdateWorkItemRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "title": title,
        }))
        .expect("update request");
        self.service.update(request).await.expect("rename the item")
    }

    /// Close the item with `status`.
    pub async fn close(&self, item: &WorkItem, status: WorkStatus) -> WorkItem {
        let current = self.current(item).await;
        self.service
            .close(CloseWorkItemRequest {
                id: current.id,
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                status,
            })
            .await
            .expect("close the item")
    }

    /// Make `entry` a direct entry of `parent`: a `parent` edge from the
    /// entry to it.
    pub async fn link_entry(&self, entry: &WorkItem, parent: &WorkItem) {
        let request: LinkWorkItemsRequest = serde_json::from_value(json!({
            "kind": "parent",
            "from_id": entry.id,
            "to_id": parent.id,
        }))
        .expect("link request");
        self.service
            .link(request)
            .await
            .expect("link the entry to its parent");
    }

    /// The request of `waiting-worker` to wait on the item.
    pub fn wait_request(
        item: &WorkItem,
        until: &str,
        on: Option<&str>,
        deadline_at: DateTime<Utc>,
    ) -> OpenWorkWaitRequest {
        let mut request = json!({
            "id": item.id,
            "until": until,
            "deadline_at": deadline_at,
            "waiter": waiter(),
        });
        if let Some(on) = on {
            request["on"] = json!(on);
        }
        serde_json::from_value(request).expect("wait request")
    }

    /// Open a wait with its deadline armed; the answer is the receipt or
    /// the refusal.
    pub async fn try_wait(
        &self,
        item: &WorkItem,
        until: &str,
        on: Option<&str>,
        deadline_at: DateTime<Utc>,
    ) -> Result<WorkWaitReceipt, WorkWaitOpenError> {
        self.service
            .open_wait_with_timer(Self::wait_request(item, until, on, deadline_at))
            .await
    }

    /// Open a wait with its deadline armed. It goes on and owes nothing.
    pub async fn wait(
        &self,
        item: &WorkItem,
        until: &str,
        on: Option<&str>,
        deadline_at: DateTime<Utc>,
    ) -> WorkWait {
        let receipt = self
            .try_wait(item, until, on, deadline_at)
            .await
            .unwrap_or_else(|error| panic!("open the wait ({}): {error}", self.store_kind));
        assert_eq!(receipt.wait.item_id, item.id, "{}", self.store_kind);
        assert_eq!(
            self.state_of(&receipt.wait).await,
            "waiting",
            "a wait that was just opened goes on ({})",
            self.store_kind
        );
        receipt.wait
    }

    /// The wait as the store holds it now.
    pub async fn stored(&self, wait: &WorkWait) -> WorkWait {
        self.store
            .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored")
    }

    /// How the stored wait stands, as the word its status carries:
    /// `waiting`, `satisfied` or `timed_out`.
    pub async fn state_of(&self, wait: &WorkWait) -> String {
        let stored = serde_json::to_value(self.stored(wait).await).expect("wait as JSON");
        stored["status"]["state"]
            .as_str()
            .expect("a wait's status names its state")
            .to_string()
    }

    /// The wakes the store owes and no host has delivered, in this
    /// namespace.
    pub async fn owed(&self) -> Vec<WorkWaitWake> {
        self.service
            .undelivered_wait_wakes(None, None, 64)
            .await
            .expect("the host's read of owed wakes")
    }

    /// The owed wakes of one wait.
    pub async fn owed_of(&self, wait: &WorkWait) -> Vec<WorkWaitWake> {
        self.owed()
            .await
            .into_iter()
            .filter(|wake| wake.wait_id == wait.wait_id)
            .collect()
    }

    /// The trusted host reports that it is `observed_at`.
    pub async fn observe(
        &self,
        wait: &WorkWait,
        observed_at: DateTime<Utc>,
    ) -> WorkWaitDeadlineObservation {
        let request: ObserveWaitDeadlineRequest = serde_json::from_value(json!({
            "wait_id": wait.wait_id,
            "observed_at": observed_at,
        }))
        .expect("observation request");
        self.service
            .observe_wait_deadline(request)
            .await
            .expect("the host's deadline observation")
    }

    /// The row of the wait in the status read, by its id.
    pub async fn status_row(&self, wait: &WorkWait) -> WorkWaitStatusRow {
        let mut request = WorkWaitStatusRequest::default();
        request.wait_id = Some(wait.wait_id.clone());
        let page = self
            .service
            .wait_status(request)
            .await
            .expect("the status read");
        assert_eq!(page.waits.len(), 1, "{}", self.store_kind);
        page.waits.into_iter().next().expect("one row")
    }

    /// The stored wait's state word and the status row say the same thing:
    /// the row's `state` is `state`, and its `ended_by` is `ended_by` as its
    /// wire word. `ended_by` is absent while a wait is waiting and on a
    /// wait for the close of the item itself.
    pub async fn assert_status_reads(
        &self,
        wait: &WorkWait,
        state: &str,
        ended_by: Option<WorkWaitWakeReason>,
    ) {
        assert_eq!(
            self.state_of(wait).await,
            state,
            "the stored wait's state ({})",
            self.store_kind
        );
        let row = serde_json::to_value(self.status_row(wait).await).expect("row as JSON");
        assert_eq!(row["state"], state, "{row} ({})", self.store_kind);
        let for_the_items_close = wait.until == WorkWaitCondition::Closed && wait.on.is_item();
        let expected = match ended_by {
            Some(reason) if !for_the_items_close => {
                serde_json::to_value(reason).expect("reason as JSON")
            }
            _ => Value::Null,
        };
        assert_eq!(
            row.get("ended_by").cloned().unwrap_or(Value::Null),
            expected,
            "the status row's `ended_by` says what the wake's reason says, and is absent on a \
             wait for the close of the item itself: {row} ({})",
            self.store_kind
        );
    }

    /// The wait ended, not by its deadline, and owes its waiter, and nobody
    /// else, one wake with `reason`, named for `item`. A wait for evidence
    /// that its item's close ended reads `item_closed`; every other such
    /// wait reads `satisfied`. The status row agrees with the wake.
    pub async fn assert_ended_for_the_waiter(
        &self,
        wait: &WorkWait,
        item: &WorkItem,
        reason: WorkWaitWakeReason,
    ) {
        let state = if reason == WorkWaitWakeReason::ItemClosedFirst
            && wait.until == WorkWaitCondition::Evidence
        {
            "item_closed"
        } else {
            "satisfied"
        };
        self.assert_status_reads(wait, state, Some(reason)).await;
        let owed = self.owed_of(wait).await;
        assert_eq!(
            owed.len(),
            1,
            "one wake, the waiter's, and none for an owner ({}): {owed:?}",
            self.store_kind
        );
        assert_eq!(
            owed[0].recipient.kind(),
            WorkWaitWakeRecipientKind::Waiter,
            "{owed:?}"
        );
        assert_eq!(owed[0].reason, reason, "{owed:?}");
        assert_eq!(owed[0].item_id, item.id, "{owed:?}");
    }

    /// The wait goes on and owes nobody a wake.
    pub async fn assert_still_waiting(&self, wait: &WorkWait, after: &str) {
        assert_eq!(
            self.state_of(wait).await,
            "waiting",
            "the wait goes on after {after} ({})",
            self.store_kind
        );
        self.assert_status_reads(wait, "waiting", None).await;
        let owed = self.owed_of(wait).await;
        assert!(
            owed.is_empty(),
            "a wait that goes on owes nobody a wake after {after} ({}): {owed:?}",
            self.store_kind
        );
    }
}
