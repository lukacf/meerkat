//! What a write whose caller is gone still owes: its notices.
//!
//! A service write tells the host's commit observer of each item and each
//! attention binding it advanced, once the store has answered. On the SQLite
//! store a store call is handed to a blocking thread, so a caller can be
//! dropped while its call waits there (a tool call past its deadline, an
//! aborted task), and the write is then made behind it. An observer that is
//! not told of such a write learns of it at the item's next write or at the
//! host's next start, and no sooner: a host's pursuit of an item asks its
//! pursuers only when it is told.
//!
//! The rows here hold the service to telling the observer of such a write as
//! of any other: once, after the commit, and of nothing that was not
//! written.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meerkat_core::SessionId;
use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};
use serde_json::json;

use crate::store_worker_rows::{
    HANG_GUARD, HeldWriteLock, SETTLE, Through, cut_while_its_write_waits, opened,
};
use crate::{
    AttentionBindingRequest, AttentionPauseRequest, AttentionTargetRealmResolver,
    ClaimWorkItemRequest, CloseWorkItemRequest, CreateWorkItemRequest, GoalCreateRequest,
    SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAdmissionKey, WorkAttentionBindingId,
    WorkGraphCommitNotice, WorkGraphCommitObserver, WorkGraphError, WorkGraphService, WorkItem,
    WorkItemFilter, WorkItemId, WorkNamespace, WorkOwnerKey, WorkStatus,
};

/// What one notice names: the item, the binding where it is the notice of
/// one, and the revision the write left the item at where it is the notice
/// of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Told {
    pub(crate) item: WorkItemId,
    pub(crate) binding: Option<WorkAttentionBindingId>,
    pub(crate) item_revision: Option<u64>,
}

impl Told {
    fn of_item(item: &WorkItem) -> Self {
        Self {
            item: item.id.clone(),
            binding: None,
            item_revision: Some(item.revision),
        }
    }

    fn of_binding(item: &WorkItemId, binding: &WorkAttentionBindingId) -> Self {
        Self {
            item: item.clone(),
            binding: Some(binding.clone()),
            item_revision: None,
        }
    }
}

/// Keeps every notice it is given, in order.
#[derive(Default)]
pub(crate) struct Recorder(Mutex<Vec<Told>>);

impl Recorder {
    /// What the notices given since the last call name, in order.
    pub(crate) fn taken(&self) -> Vec<Told> {
        std::mem::take(&mut *self.0.lock().expect("the recorded notices"))
    }
}

impl WorkGraphCommitObserver for Recorder {
    fn committed(&self, notice: WorkGraphCommitNotice) {
        self.0.lock().expect("the recorded notices").push(Told {
            item: notice.item_id().clone(),
            binding: notice.binding_id().cloned(),
            item_revision: notice.item_revision(),
        });
    }
}

/// A store on a file, a service over it whose observer records, and a
/// runtime of two workers to make the calls on.
struct Observed {
    runtime: tokio::runtime::Runtime,
    path: std::path::PathBuf,
    service: WorkGraphService,
    recorder: Arc<Recorder>,
    _dir: tempfile::TempDir,
}

impl Observed {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime of two workers");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store: Arc<SqliteWorkGraphStore> = opened(&path);
        let recorder = Arc::new(Recorder::default());
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default())
            .with_commit_observer(recorder.clone());
        Self {
            runtime,
            path,
            service,
            recorder,
            _dir: dir,
        }
    }

    /// Make `write` through the service and drop its caller while the write
    /// waits in its store call. When this returns the write has ended.
    fn cut<W, Answer>(&self, write: impl FnOnce(WorkGraphService) -> W)
    where
        W: Future<Output = Answer> + Send + 'static,
        Answer: Send + 'static,
    {
        cut_while_its_write_waits(
            &self.runtime,
            &self.path,
            Through::TheService,
            write(self.service.clone()),
        );
    }

    fn item(&self, id: &WorkItemId) -> WorkItem {
        self.runtime
            .block_on(self.service.get(None, None, id.clone()))
            .expect("the item")
    }

    fn items(&self) -> Vec<WorkItem> {
        self.runtime
            .block_on(self.service.list(WorkItemFilter::default()))
            .expect("the items")
    }
}

fn titled(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

fn described(item: &WorkItem, description: &str) -> UpdateWorkItemRequest {
    serde_json::from_value(json!({
        "id": item.id,
        "expected_revision": item.revision,
        "description": description,
    }))
    .expect("an update")
}

fn claimed_by_a_worker(item: &WorkItem) -> ClaimWorkItemRequest {
    serde_json::from_value(json!({
        "id": item.id,
        "expected_revision": item.revision,
        "owner": { "key": { "kind": "label", "id": "a-worker" } },
    }))
    .expect("a claim")
}

fn cancelled(item: &WorkItem) -> CloseWorkItemRequest {
    CloseWorkItemRequest {
        id: item.id.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: item.revision,
        status: WorkStatus::Cancelled,
    }
}

fn a_goal() -> GoalCreateRequest {
    serde_json::from_value(json!({
        "title": "a goal",
        "target": {
            "kind": "session",
            "session_id": "019e63c2-0000-7000-8000-0000000000c1",
        },
        "mode": "pursue",
    }))
    .expect("a goal request")
}

/// A write whose caller is dropped while it waits in its store call is made
/// behind that caller, and the commit observer is told of it as of any other
/// write: once for each item and binding it advanced, at the revision the
/// write left. The row cuts a create, an update, a claim, a close, the
/// creation of a goal (told for its item and for its binding) and the pause
/// of the goal's binding.
#[test]
fn a_write_whose_caller_is_dropped_in_its_store_call_is_told_once_it_is_made() {
    let observed = Observed::new();

    // A create.
    observed.cut(|service| async move { service.create(titled("an item")).await });
    let created = observed.items().pop().expect("the create was made");
    assert_eq!(
        observed.recorder.taken(),
        [Told::of_item(&created)],
        "the create"
    );

    // An update, at the revision its caller read.
    let update = described(&created, "revised");
    observed.cut(|service| async move { service.update(update).await });
    let updated = observed.item(&created.id);
    assert_eq!(updated.description.as_deref(), Some("revised"));
    assert_eq!(
        observed.recorder.taken(),
        [Told::of_item(&updated)],
        "the update"
    );

    // A claim.
    let claim = claimed_by_a_worker(&updated);
    observed.cut(|service| async move { service.claim(claim).await });
    let claimed = observed.item(&created.id);
    assert!(claimed.claim.is_some(), "the claim was made: {claimed:?}");
    assert_eq!(
        observed.recorder.taken(),
        [Told::of_item(&claimed)],
        "the claim"
    );

    // A close.
    let close = cancelled(&claimed);
    observed.cut(|service| async move { service.close(close).await });
    let closed = observed.item(&created.id);
    assert_eq!(closed.status, WorkStatus::Cancelled);
    assert_eq!(
        observed.recorder.taken(),
        [Told::of_item(&closed)],
        "the close"
    );

    // The creation of a goal: its item and its binding, in that order.
    observed.cut(|service| async move { service.create_goal(a_goal()).await });
    let goal = observed
        .items()
        .into_iter()
        .find(|item| item.id != created.id)
        .expect("the goal was made");
    let told = observed.recorder.taken();
    let [of_the_item, of_the_binding] = told.as_slice() else {
        panic!("the creation of a goal is told twice: {told:?}");
    };
    assert_eq!(of_the_item, &Told::of_item(&goal), "the goal's item");
    let binding = of_the_binding
        .binding
        .clone()
        .expect("the second notice names the goal's binding");
    assert_eq!(
        of_the_binding,
        &Told::of_binding(&goal.id, &binding),
        "the goal's binding"
    );

    // A pause of that binding.
    let standing = observed
        .runtime
        .block_on(observed.service.attention_binding(AttentionBindingRequest {
            binding_id: binding.clone(),
            realm_id: None,
            namespace: None,
        }))
        .expect("the goal's binding")
        .attention;
    let pause = AttentionPauseRequest {
        binding_id: binding.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: standing.machine_state.revision,
        until: None,
    };
    observed.cut(|service| async move { service.pause_attention(pause).await });
    assert_eq!(
        observed.recorder.taken(),
        [Told::of_binding(&goal.id, &binding)],
        "the pause"
    );
}

/// A write whose caller stays is told exactly once, as it was: a write does
/// not get a second notice from being made as a unit.
#[test]
fn a_write_whose_caller_stays_is_told_exactly_once() {
    let observed = Observed::new();
    let service = &observed.service;

    let created = observed
        .runtime
        .block_on(service.create(titled("an item")))
        .expect("the create");
    assert_eq!(observed.recorder.taken(), [Told::of_item(&created)]);

    let updated = observed
        .runtime
        .block_on(service.update(described(&created, "revised")))
        .expect("the update");
    assert_eq!(observed.recorder.taken(), [Told::of_item(&updated)]);

    let claimed = observed
        .runtime
        .block_on(service.claim(claimed_by_a_worker(&updated)))
        .expect("the claim");
    assert_eq!(observed.recorder.taken(), [Told::of_item(&claimed)]);

    let closed = observed
        .runtime
        .block_on(service.close(cancelled(&claimed)))
        .expect("the close");
    assert_eq!(observed.recorder.taken(), [Told::of_item(&closed)]);

    let goal = observed
        .runtime
        .block_on(service.create_goal(a_goal()))
        .expect("the goal");
    assert_eq!(
        observed.recorder.taken(),
        [
            Told::of_item(&goal.item),
            Told::of_binding(&goal.item.id, &goal.attention.binding_id),
        ]
    );
}

/// A cut call whose store call writes nothing tells nothing. A create under
/// a key that already admitted an item is answered that item and makes no
/// second one; with its caller dropped in the store call it still makes
/// none, and the observer hears nothing of it. A claim that names a
/// revision the item is not at is refused by the store inside its write;
/// with its caller dropped there it is still refused, the item is as it
/// was, and the observer hears nothing of it either.
#[test]
fn a_cut_call_that_writes_nothing_tells_nothing() {
    let observed = Observed::new();
    let key = || WorkAdmissionKey::new("admitted-once").expect("an admission key");

    observed
        .runtime
        .block_on(observed.service.create_idempotent(key(), titled("an item")))
        .expect("the keyed create");
    let made = observed.items();
    assert_eq!(made.len(), 1, "the key admitted one item");
    assert_eq!(observed.recorder.taken(), [Told::of_item(&made[0])]);

    // The repeat under the key.
    let again = key();
    observed
        .cut(|service| async move { service.create_idempotent(again, titled("an item")).await });
    assert_eq!(observed.items(), made, "the repeat made no second item");
    let told = observed.recorder.taken();
    assert!(
        told.is_empty(),
        "nothing is told of a call that wrote nothing: {told:?}"
    );

    // A claim at a revision the item is not at.
    let mut stale = claimed_by_a_worker(&made[0]);
    stale.expected_revision += 1;
    observed.cut(|service| async move { service.claim(stale).await });
    assert_eq!(observed.items(), made, "the refused claim wrote nothing");
    let told = observed.recorder.taken();
    assert!(
        told.is_empty(),
        "nothing is told of a write the store refused: {told:?}"
    );
}

/// Records what its caller's store work owner counted at the moment it was
/// told of a write.
struct CountsWhenTold {
    owner: StoreWorkOwner,
    counted: Mutex<Vec<usize>>,
}

impl CountsWhenTold {
    fn taken(&self) -> Vec<usize> {
        std::mem::take(&mut *self.counted.lock().expect("the recorded counts"))
    }
}

impl WorkGraphCommitObserver for CountsWhenTold {
    fn committed(&self, _notice: WorkGraphCommitNotice) {
        self.counted
            .lock()
            .expect("the recorded counts")
            .push(self.owner.in_flight());
    }
}

/// The rest of a cut write is counted by its caller's store work owner
/// until its notices are given, so a host that waits for the owner is past
/// the notices when the count is zero. The observer here reads the count
/// when it is told: one for a cut write (the rest of its unit; its store
/// call has returned by then), and none for a write whose caller stayed.
#[test]
fn a_cut_write_is_told_while_its_callers_owner_still_counts_it() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime of two workers");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let owner = StoreWorkOwner::new();
    let observer = Arc::new(CountsWhenTold {
        owner: owner.clone(),
        counted: Mutex::default(),
    });
    let service = WorkGraphService::with_scope(opened(&path), "realm", WorkNamespace::default())
        .with_commit_observer(observer.clone());

    // A write whose caller stays.
    runtime
        .block_on(with_store_work_owner(owner.clone(), {
            let service = service.clone();
            async move { service.create(titled("its caller stays")).await }
        }))
        .expect("the create");
    assert_eq!(observer.taken(), [0], "a write whose caller stayed");

    // A write whose caller is dropped while it waits for the write lock.
    let held = HeldWriteLock::take(&path);
    let caller = runtime.spawn(with_store_work_owner(owner.clone(), async move {
        service.create(titled("its caller is cut")).await
    }));
    let began = Instant::now();
    while owner.in_flight() == 0 {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the write was handed to a blocking thread"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(SETTLE);
    caller.abort();
    assert!(
        runtime
            .block_on(caller)
            .is_err_and(|ended| ended.is_cancelled()),
        "the caller is gone"
    );
    assert_eq!(
        owner.in_flight(),
        2,
        "the store call and the rest of the unit are counted"
    );
    assert!(
        observer.taken().is_empty(),
        "nothing is told before the write"
    );

    held.release();
    runtime
        .block_on(async { tokio::time::timeout(HANG_GUARD, owner.settled()).await })
        .expect("the write ends once the lock is free");
    assert_eq!(
        observer.taken(),
        [1],
        "the write was told while the rest of its unit was still counted"
    );
}

/// A host's answer about a session that waits until the row lets it be
/// given, and says when it was asked for: what a call waits for before it
/// has written anything.
#[derive(Default)]
struct AskedAndHeld {
    asked: AtomicBool,
    answer: tokio::sync::Notify,
}

#[async_trait]
impl AttentionTargetRealmResolver for AskedAndHeld {
    async fn member_owner_key_for_session(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
        self.asked.store(true, Ordering::SeqCst);
        self.answer.notified().await;
        Ok(None)
    }
}

/// A call that is cut before its store write writes nothing and tells
/// nothing: what a call reads and asks before it writes is its caller's and
/// ends with its caller. The creation of a goal asks the host whose session
/// its target is before it writes. The row drops the caller while the host
/// has not answered, and then lets the host answer.
#[test]
fn a_call_cut_before_its_store_write_writes_nothing_and_tells_nothing() {
    let observed = Observed::new();
    let host = Arc::new(AskedAndHeld::default());
    let service = observed
        .service
        .clone()
        .with_attention_realm_resolver(host.clone());
    let owner = StoreWorkOwner::new();
    let caller = observed
        .runtime
        .spawn(with_store_work_owner(owner.clone(), async move {
            service.create_goal(a_goal()).await
        }));
    let began = Instant::now();
    while !host.asked.load(Ordering::SeqCst) {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the host is asked whose session the target is"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    caller.abort();
    assert!(
        observed
            .runtime
            .block_on(caller)
            .is_err_and(|ended| ended.is_cancelled()),
        "the caller is gone"
    );
    assert_eq!(owner.in_flight(), 0, "nothing of the call is left running");

    // The host's answer comes now, to nobody.
    host.answer.notify_one();
    std::thread::sleep(SETTLE);
    assert!(observed.items().is_empty(), "nothing was written");
    let told = observed.recorder.taken();
    assert!(told.is_empty(), "nothing was told: {told:?}");
}

/// The places that tell of a write, read from the sources.
///
/// A notice its caller gives outside a unit is lost with a cut caller, and
/// a site with no cut row of its own would lose it unseen. The rows above
/// cut seven kinds of write. This module holds every site to the form.
///
/// In the service no notice is given through the caller's own value
/// (`self.notify_item(`, `self.notify_binding(`): each is given through the
/// copy a unit is handed (`service.notify_...`), inside that unit. In the
/// order service the notices of a step, for writes, readiness and an
/// order that moved, are given in one function, which is the step's unit.
///
/// The sources are read as the formatter leaves them: a unit begins on a
/// line that holds `.unit(` and ends on the first later line that is `})`
/// at the same indentation.
mod the_places_that_tell {
    const SERVICE: &str = include_str!("service.rs");
    const SERVICE_TARGETS: &str = include_str!("service/targets.rs");
    const ORDER_SERVICE: &str = include_str!("order_service.rs");

    /// The lines of `source` that are code, each with its number.
    fn code(source: &str) -> Vec<(usize, &str)> {
        source
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line))
            .filter(|(_, line)| !line.trim_start().starts_with("//"))
            .collect()
    }

    fn indentation(line: &str) -> usize {
        line.len() - line.trim_start().len()
    }

    /// The line a unit begins on, for a line inside one: the nearest line
    /// before `at` that holds `.unit(`, with no end of that unit between
    /// the two.
    fn unit_around(lines: &[(usize, &str)], at: usize) -> Option<usize> {
        let before: Vec<&(usize, &str)> = lines.iter().filter(|(number, _)| *number < at).collect();
        let (begins, begin) = before
            .iter()
            .rev()
            .find(|(_, line)| line.contains(".unit("))
            .map(|(number, line)| (*number, *line))?;
        let end = format!("{}}})", " ".repeat(indentation(begin)));
        let ended = before
            .iter()
            .any(|(number, line)| *number > begins && **line == end);
        (!ended).then_some(begins)
    }

    /// The notices a service source gives through a unit's copy of the
    /// service: each with the line its unit begins on.
    fn told_through_units(name: &str, source: &str) -> Vec<usize> {
        let lines = code(source);
        let by_the_caller: Vec<&(usize, &str)> = lines
            .iter()
            .filter(|(_, line)| {
                line.contains("self.notify_item(")
                    || line.contains("self.notify_binding(")
                    || line.contains("self.notify_dependencies_ready(")
            })
            .collect();
        assert!(
            by_the_caller.is_empty(),
            "{name}: a notice is given by the caller's own service value, outside a unit: \
             {by_the_caller:?}"
        );
        lines
            .iter()
            .filter(|(_, line)| {
                line.contains("service.notify_item(")
                    || line.contains("service.notify_binding(")
                    || line.contains("service.notify_dependencies_ready(")
            })
            .map(|(number, line)| {
                unit_around(&lines, *number).unwrap_or_else(|| {
                    panic!("{name}:{number}: a notice outside a unit: {}", line.trim())
                })
            })
            .collect()
    }

    fn units(told: &[usize]) -> usize {
        let mut units = told.to_vec();
        units.dedup();
        units.len()
    }

    /// Every notice of an item or binding write is given inside a unit:
    /// seventeen notices of fourteen units in the service, five of four in
    /// its part for targets.
    #[test]
    fn every_notice_of_an_item_write_is_given_inside_a_unit() {
        let service = told_through_units("service.rs", SERVICE);
        assert_eq!(
            (service.len(), units(&service)),
            (17, 14),
            "the notices of service.rs and the units that give them: {service:?}"
        );
        let targets = told_through_units("service/targets.rs", SERVICE_TARGETS);
        assert_eq!(
            (targets.len(), units(&targets)),
            (5, 4),
            "the notices of service/targets.rs and the units that give them: {targets:?}"
        );
    }

    /// The notices of an order step are given in one function, which the
    /// order service calls once, inside a unit.
    #[test]
    fn the_notices_of_an_order_step_are_given_inside_its_unit() {
        let lines = code(ORDER_SERVICE);
        let numbers_of = |what: &str| -> Vec<usize> {
            lines
                .iter()
                .filter(|(_, line)| line.contains(what))
                .map(|(number, _)| *number)
                .collect()
        };
        let [begins] = numbers_of("async fn committed_step_and_its_notices(")[..] else {
            panic!("the function that gives a step's notices is declared once");
        };
        let ends = lines
            .iter()
            .find(|(number, line)| *number > begins && *line == "    }")
            .map(|(number, _)| *number)
            .expect("the function ends");
        for notice in [
            "self.notify_item(",
            "self.notify_dependencies_ready(",
            ".exchange_order_moved(",
        ] {
            let given = numbers_of(notice);
            assert!(
                matches!(given[..], [at] if begins < at && at < ends),
                "`{notice}` is given once, inside the function of a step's notices \
                 (lines {begins} to {ends}): {given:?}"
            );
        }
        let [called] = numbers_of(".committed_step_and_its_notices(")[..] else {
            panic!("the function that gives a step's notices is called once");
        };
        assert!(
            unit_around(&lines, called).is_some(),
            "order_service.rs:{called}: a step's commit and notices are made outside a unit"
        );
    }
}
