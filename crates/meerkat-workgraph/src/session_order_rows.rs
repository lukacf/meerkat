//! The order of one session's WorkGraph calls.
//!
//! The tool calls of one model response are polled by one task, in the
//! response's order. While a call on the SQLite store ran its work inside
//! its first poll, the calls of a response were made one after another in
//! that order: a model could issue a write and, in the same response, a
//! second write that names the revision the first leaves, or a read of what
//! the first wrote. Handed to blocking threads, the store work of those
//! calls would run at the same time.
//!
//! The adapter a session's WorkGraph tools are wrapped in keeps the order:
//! a call through it is made once every earlier call through it has its
//! answer. The rows hold it to that, and to what the order must not cost: a
//! call that is cut while it waits for its place holds nobody, a call that
//! is cut while a write of it is under way keeps the place only until that
//! write has been made and told, and the calls of another session do not
//! wait.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};
use meerkat_core::types::{SessionId, ToolCallView};
use meerkat_core::{AgentToolDispatcher, ToolDispatchContext, ToolError};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::cut_caller_rows::Recorder;
use crate::store_worker_rows::{HANG_GUARD, HeldWriteLock, PROMPTLY, SETTLE, opened, service_over};
use crate::{CurrentSessionWorkGraphToolDispatcher, SqliteWorkGraphStore, WorkGraphToolSurface};

/// The WorkGraph tools a host installs over `store`: one tool surface. A
/// host hands the same surface to every session it builds.
fn installed_over(store: &Arc<SqliteWorkGraphStore>) -> Arc<dyn AgentToolDispatcher> {
    Arc::new(WorkGraphToolSurface::new(service_over(store)))
}

/// The WorkGraph tools of one session, as a session is given them: the
/// installed surface inside the session's own adapter.
fn tools_of_a_session(
    installed: &Arc<dyn AgentToolDispatcher>,
    session: &str,
) -> Arc<CurrentSessionWorkGraphToolDispatcher> {
    Arc::new(CurrentSessionWorkGraphToolDispatcher::new(
        installed.clone(),
        SessionId::parse(session).expect("a session id"),
    ))
}

const ONE_SESSION: &str = "019e63c2-0000-7000-8000-0000000000d1";
const ANOTHER_SESSION: &str = "019e63c2-0000-7000-8000-0000000000d2";

/// One call through `tools`, answered as the tool's JSON result.
async fn call(
    tools: &dyn AgentToolDispatcher,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    call_by(Entry::Plain, tools, name, args).await
}

/// The three ways into a dispatcher. The agent loop resolves a call's
/// execution plan and dispatches it resolved; the other two are what a host
/// calls directly. Each of them takes the session's place.
#[derive(Debug, Clone, Copy)]
enum Entry {
    Plain,
    WithContext,
    Resolved,
}

/// One call through `tools` by `entry`, answered as the tool's JSON result.
async fn call_by(
    entry: Entry,
    tools: &dyn AgentToolDispatcher,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let args = RawValue::from_string(args.to_string()).expect("raw tool arguments");
    let view = ToolCallView {
        id: "call-of-an-order-row",
        name,
        args: &args,
    };
    let context = ToolDispatchContext::default();
    let outcome = match entry {
        Entry::Plain => tools.dispatch(view).await?,
        Entry::WithContext => tools.dispatch_with_context(view, &context).await?,
        Entry::Resolved => {
            let resolution = meerkat_core::ToolExecutionResolutionContext::new(
                meerkat_core::ToolDeadlineChain::new(vec![
                    meerkat_core::ToolDeadlineContributor::finite(
                        meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                        Duration::from_mins(10),
                    ),
                ])
                .expect("a deadline chain"),
            );
            let plan = tools
                .resolve_execution_plan(view, &context, &resolution)
                .map_err(ToolError::from)?;
            tools
                .dispatch_resolved_with_context(view, &context, &plan)
                .await?
        }
    };
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON"))
}

/// A new item: its id and its revision.
async fn created(tools: &dyn AgentToolDispatcher, title: &str) -> (Value, u64) {
    let item = call(
        tools,
        "workgraph_create",
        json!({ "title": title, "answer": "full" }),
    )
    .await
    .expect("the create")["item"]
        .clone();
    let revision = item["revision"].as_u64().expect("a revision");
    (item["id"].clone(), revision)
}

/// The item as `workgraph_get` reads it.
async fn read(tools: &dyn AgentToolDispatcher, id: &Value) -> Value {
    call(tools, "workgraph_get", json!({ "id": id }))
        .await
        .expect("the read")["item"]
        .clone()
}

/// The arguments of an update that names the revision it expects.
fn retitled(id: &Value, expected_revision: u64, title: &str) -> Value {
    json!({ "id": id, "expected_revision": expected_revision, "title": title })
}

/// The arguments of a claim that names the revision it expects.
fn claimed_at(id: &Value, expected_revision: u64) -> Value {
    json!({
        "id": id,
        "expected_revision": expected_revision,
        "owner": { "key": { "kind": "label", "id": "a-worker" } },
    })
}

/// Waits until the store work `owner` counts has reached its wait: one
/// piece of work in flight, and still one after the time a call needs for
/// what it reads before it writes.
async fn until_its_write_waits(owner: &StoreWorkOwner) {
    let began = std::time::Instant::now();
    while owner.in_flight() == 0 {
        assert!(
            began.elapsed() < HANG_GUARD,
            "the write was handed to a blocking thread"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        owner.in_flight(),
        1,
        "the write waits on its blocking thread"
    );
}

/// The calls one task makes through a session's tools are applied in the
/// order the task made them: a write that names the revision an earlier
/// write of the same task leaves is admitted, and a read sees the writes
/// before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_calls_one_task_makes_through_a_sessions_tools_are_applied_in_their_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = opened(&dir.path().join("workgraph.sqlite3"));
    let tools = tools_of_a_session(&installed_over(&store), ONE_SESSION);
    let tools: &dyn AgentToolDispatcher = tools.as_ref();

    // Two writes of one item, the second naming the revision the first
    // leaves, as one response of a model makes them: seven times by each
    // of the dispatcher's three entries.
    let (id, mut revision) = created(tools, "made").await;
    let entries = [Entry::Plain, Entry::WithContext, Entry::Resolved];
    for (round, entry) in entries.into_iter().cycle().take(21).enumerate() {
        let (first, second) = tokio::join!(
            call_by(
                entry,
                tools,
                "workgraph_update",
                retitled(&id, revision, &format!("first of round {round}")),
            ),
            call_by(
                entry,
                tools,
                "workgraph_update",
                retitled(&id, revision + 1, &format!("second of round {round}")),
            ),
        );
        first.unwrap_or_else(|refused| panic!("the first write by {entry:?}: {refused:?}"));
        second.unwrap_or_else(|refused| {
            panic!(
                "the second write by {entry:?}, which names the revision the first leaves: \
                 {refused:?}"
            )
        });
        revision += 2;
        let item = read(tools, &id).await;
        assert_eq!(item["title"], json!(format!("second of round {round}")));
        assert_eq!(item["revision"], json!(revision));
    }

    // A claim, an update that names the revision the claim leaves, and a
    // read behind both. What a claim adds to an item's revision is read
    // from a claim made alone, on an item made the same way.
    let (alone, before_its_claim) = created(tools, "claimed alone").await;
    call(
        tools,
        "workgraph_claim",
        claimed_at(&alone, before_its_claim),
    )
    .await
    .expect("the claim made alone");
    let a_claim_adds = read(tools, &alone).await["revision"]
        .as_u64()
        .expect("a revision")
        - before_its_claim;

    let (id, revision) = created(tools, "claimed and updated").await;
    let (claim, update, read_behind) = tokio::join!(
        call(tools, "workgraph_claim", claimed_at(&id, revision)),
        call(
            tools,
            "workgraph_update",
            retitled(&id, revision + a_claim_adds, "updated by its claimer"),
        ),
        call(tools, "workgraph_get", json!({ "id": id })),
    );
    claim.expect("the claim");
    update.expect("the update, which names the revision the claim leaves");
    let seen = read_behind.expect("the read")["item"].clone();
    assert_eq!(
        seen["title"],
        json!("updated by its claimer"),
        "a read sees the writes before it"
    );
    assert_eq!(seen["revision"], json!(revision + a_claim_adds + 1));
}

/// A call that is cut while it waits for the place leaves the line and
/// holds nobody. A call that is cut while it has the place and a write of
/// it is under way keeps the place until that write has been made: the call
/// behind it is answered after the write and sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_call_holds_the_calls_behind_it_only_while_its_write_is_under_way() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let tools = tools_of_a_session(&installed_over(&store), ONE_SESSION);
    let (id, revision) = created(tools.as_ref(), "before the cut write").await;

    // A write that has the place and waits for the file's write lock.
    let held = HeldWriteLock::take(&path);
    let owner = StoreWorkOwner::new();
    let with_the_place = tokio::spawn(with_store_work_owner(owner.clone(), {
        let (tools, id) = (tools.clone(), id.clone());
        async move {
            call(
                tools.as_ref(),
                "workgraph_update",
                retitled(&id, revision, "written before the next call"),
            )
            .await
        }
    }));
    until_its_write_waits(&owner).await;

    // Two reads behind it, in the order they are made: each waits for the
    // place.
    let reads_behind = |tools: Arc<CurrentSessionWorkGraphToolDispatcher>, id: Value| async move {
        call(tools.as_ref(), "workgraph_get", json!({ "id": id })).await
    };
    let waits_and_is_cut = tokio::spawn(reads_behind(tools.clone(), id.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let waits_behind_both = tokio::spawn(reads_behind(tools.clone(), id.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !waits_and_is_cut.is_finished() && !waits_behind_both.is_finished(),
        "a call of the session waits for the call before it"
    );

    // The call that waited is cut, then the call that had the place.
    waits_and_is_cut.abort();
    with_the_place.abort();
    assert!(
        with_the_place
            .await
            .is_err_and(|ended| ended.is_cancelled()),
        "the call that had the place is gone"
    );

    // The write of the cut call still waits for the file's write lock, and
    // it keeps the place: the read behind it is not answered in front of
    // it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !waits_behind_both.is_finished(),
        "the call behind the cut write waits for that write"
    );

    // Once the lock is free the cut write is made. The read behind it is
    // answered then, and sees it; the call that was cut while it waited
    // held nobody.
    held.release();
    let seen = tokio::time::timeout(HANG_GUARD, waits_behind_both)
        .await
        .expect("the call behind the cut write is answered once the write is made")
        .expect("its task")
        .expect("the read")["item"]
        .clone();
    assert_eq!(seen["title"], json!("written before the next call"));
    assert_eq!(seen["revision"], json!(revision + 1));
    tokio::time::timeout(PROMPTLY, owner.settled())
        .await
        .expect("the store work of the cut call has ended");
}

/// The write of a call that is cut while it has the place is made, and
/// told, before the session's next call is applied: the place stays with
/// that write until it has ended. The next call here is a write that names
/// the revision the cut write leaves, so it is admitted only behind it.
///
/// By each of the dispatcher's three entries: the agent loop dispatches a
/// call resolved, and a host calls the other two. Each of them hands its
/// place to the call it makes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_write_of_a_cut_call_is_made_and_told_before_the_sessions_next_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    let recorder = Arc::new(Recorder::default());
    let installed: Arc<dyn AgentToolDispatcher> = Arc::new(WorkGraphToolSurface::new(
        service_over(&store).with_commit_observer(recorder.clone()),
    ));
    let tools = tools_of_a_session(&installed, ONE_SESSION);

    for entry in [Entry::Plain, Entry::WithContext, Entry::Resolved] {
        let (id, revision) = created(tools.as_ref(), "before the cut write").await;
        recorder.taken();

        // A write that has the place and waits for the file's write lock.
        let held = HeldWriteLock::take(&path);
        let owner = StoreWorkOwner::new();
        let cut = tokio::spawn(with_store_work_owner(owner.clone(), {
            let (tools, id) = (tools.clone(), id.clone());
            async move {
                call_by(
                    entry,
                    tools.as_ref(),
                    "workgraph_update",
                    retitled(&id, revision, "the cut write"),
                )
                .await
            }
        }));
        until_its_write_waits(&owner).await;

        // The session's next call: a write that names the revision the
        // first one leaves.
        let next = tokio::spawn({
            let (tools, id) = (tools.clone(), id.clone());
            async move {
                call_by(
                    entry,
                    tools.as_ref(),
                    "workgraph_update",
                    retitled(&id, revision + 1, "the next write"),
                )
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;

        // The call that had the place is cut. Its write still waits for
        // the file's write lock, and the next call waits for that write.
        cut.abort();
        assert!(
            cut.await.is_err_and(|ended| ended.is_cancelled()),
            "{entry:?}: the call that had the place is gone"
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !next.is_finished(),
            "{entry:?}: the session's next call waits for the write of the cut call"
        );

        // Once the lock is free the cut write is made, and then the next
        // one, which is admitted because it is applied behind it.
        held.release();
        tokio::time::timeout(HANG_GUARD, next)
            .await
            .unwrap_or_else(|_| {
                panic!("{entry:?}: the next call is answered once the lock is free")
            })
            .expect("its task")
            .unwrap_or_else(|refused| {
                panic!(
                    "{entry:?}: the next write, which names the revision the cut write leaves: \
                     {refused:?}"
                )
            });
        let after = read(tools.as_ref(), &id).await;
        assert_eq!(after["title"], json!("the next write"), "{entry:?}");
        assert_eq!(after["revision"], json!(revision + 2), "{entry:?}");
        let told: Vec<Option<u64>> = recorder
            .taken()
            .into_iter()
            .map(|told| told.item_revision)
            .collect();
        assert_eq!(
            told,
            [Some(revision + 1), Some(revision + 2)],
            "{entry:?}: each write is told, in the order of the commits"
        );
    }
}

/// The place is one session's. While a write of one session waits, a read
/// of the same session waits behind it, and a call of another session over
/// the same store is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_calls_of_two_sessions_do_not_wait_for_each_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("workgraph.sqlite3");
    let store = opened(&path);
    // One installed surface, and an adapter of its own for each session:
    // a place kept by the surface would make the two wait for each other.
    let installed = installed_over(&store);
    let one = tools_of_a_session(&installed, ONE_SESSION);
    let another = tools_of_a_session(&installed, ANOTHER_SESSION);
    let (id, revision) = created(one.as_ref(), "before the write").await;

    let held = HeldWriteLock::take(&path);
    let owner = StoreWorkOwner::new();
    let write_of_one = tokio::spawn(with_store_work_owner(owner.clone(), {
        let (one, id) = (one.clone(), id.clone());
        async move {
            call(
                one.as_ref(),
                "workgraph_update",
                retitled(&id, revision, "written by one session"),
            )
            .await
        }
    }));
    until_its_write_waits(&owner).await;

    // Another session reads while the first one's write waits.
    let seen_by_another = tokio::time::timeout(PROMPTLY, read(another.as_ref(), &id))
        .await
        .expect("a call of another session is answered while the write waits");
    assert_eq!(seen_by_another["title"], json!("before the write"));

    // The same session's own read waits behind its write.
    let read_of_one = tokio::spawn({
        let (one, id) = (one.clone(), id.clone());
        async move { read(one.as_ref(), &id).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !read_of_one.is_finished() && !write_of_one.is_finished(),
        "a read of the session waits behind the session's write"
    );

    held.release();
    tokio::time::timeout(HANG_GUARD, write_of_one)
        .await
        .expect("the write ends once the lock is free")
        .expect("its task")
        .expect("the write");
    let seen_by_one = tokio::time::timeout(HANG_GUARD, read_of_one)
        .await
        .expect("the read behind the write is answered")
        .expect("its task");
    assert_eq!(
        seen_by_one["title"],
        json!("written by one session"),
        "and sees the write before it"
    );
}
