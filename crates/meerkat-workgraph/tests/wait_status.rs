//! `workgraph_wait_status`: a read of waits for whoever opened them.
//!
//! A wait that ended owes a wake, and a host delivers it. Until the wake is
//! delivered it is owed, and before this read only the delivering host could
//! tell. The tool shows an agent its own waits: how each stands and how each
//! of its wakes stands, from facts the wait already holds. It is a read, so
//! it is offered wherever the store keeps waits, also where no host lends a
//! timer: that is where an owed wake stays owed longest.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use chrono::{Duration, Utc};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::error::ToolError;
use meerkat_core::types::{SessionId, ToolCallView};
use meerkat_workgraph::{
    CurrentSessionWorkGraphToolDispatcher, MemoryWorkGraphStore, OpenWorkWaitRequest,
    WorkGraphService, WorkGraphStore, WorkGraphToolSurface, WorkNamespace, WorkOwnerKey, WorkWait,
    WorkWaitHost, WorkWaitWakeDeliveryOutcome, WorkWaitWakeRecipientKind,
    handle_unscoped_workgraph_tools_call,
};
use serde_json::value::RawValue;
use serde_json::{Value, json};

const WAIT: &str = "workgraph_wait";
const STATUS: &str = "workgraph_wait_status";
const REALM: &str = "status-realm";

fn store() -> Arc<dyn WorkGraphStore> {
    Arc::new(MemoryWorkGraphStore::new())
}

fn service(store: &Arc<dyn WorkGraphStore>) -> WorkGraphService {
    WorkGraphService::with_scope(Arc::clone(store), REALM, WorkNamespace::default())
}

fn session(last: u8) -> SessionId {
    SessionId::parse(&format!("019e63c2-0000-7000-8000-0000000000{last:02x}")).expect("session id")
}

/// The WorkGraph tools as the composition mounts them for one session.
fn tools_of(service: &WorkGraphService, session: &SessionId) -> Arc<dyn AgentToolDispatcher> {
    Arc::new(CurrentSessionWorkGraphToolDispatcher::new(
        Arc::new(WorkGraphToolSurface::new(service.clone())),
        session.clone(),
    ))
}

/// One call through `tools`, answered as the tool's JSON result.
async fn call(
    tools: &dyn AgentToolDispatcher,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let args = RawValue::from_string(args.to_string()).expect("raw tool arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call-status-row",
            name,
            args: &args,
        })
        .await?;
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON"))
}

fn offered(tools: &dyn AgentToolDispatcher, name: &str) -> bool {
    tools.tools().iter().any(|tool| tool.name == name)
}

async fn open_item(service: &WorkGraphService, title: &str) -> Value {
    handle_unscoped_workgraph_tools_call(service, "workgraph_create", &json!({ "title": title }))
        .await
        .expect("create the item")["item"]
        .clone()
}

/// A wait of `session` on `item`, opened as an embedder opens one: recorded,
/// no timer asked.
async fn wait_of(service: &WorkGraphService, session: &SessionId, item: &Value) -> WorkWait {
    let request: OpenWorkWaitRequest = serde_json::from_value(json!({
        "id": item["id"],
        "until": "closed",
        "deadline_at": Utc::now() + Duration::hours(1),
        "waiter": { "kind": "session", "session_id": session },
    }))
    .expect("wait request");
    service.open_wait(request).await.expect("open the wait")
}

/// The wait's deadline passes: a host observes the store past it.
async fn pass_the_deadline(store: &Arc<dyn WorkGraphStore>, wait: &WorkWait) {
    let sweep = WorkWaitHost::new(Arc::clone(store))
        .observe_due(wait.deadline_at + Duration::seconds(1), 10)
        .await
        .expect("the host's sweep");
    assert_eq!(sweep.ended, 1, "{sweep:?}");
}

fn rows(answer: &Value) -> &Vec<Value> {
    answer["waits"].as_array().expect("the waits of the answer")
}

fn keys(row: &Value) -> Vec<String> {
    let mut keys: Vec<String> = row
        .as_object()
        .expect("a row is an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// An agent reads its own wait. Before the deadline the wait is waiting and
/// owes nothing; once the deadline passed it is timed out and its waiter's
/// wake is owed, and stays owed, because no host lends this store a timer
/// and none delivers. The tool is offered all the same, while the wait
/// itself is not. A row holds the wait's own facts and nothing else: no
/// waiter, no realm, no text of the item.
#[tokio::test]
async fn an_agent_reads_its_own_wait_as_owed_after_the_deadline_where_no_host_lends_a_timer() {
    let store = store();
    let service = service(&store);
    let me = session(0xa1);
    let tools = tools_of(&service, &me);
    assert!(
        offered(tools.as_ref(), STATUS),
        "the read is offered where the store keeps waits"
    );
    assert!(
        !offered(tools.as_ref(), WAIT),
        "no timer is lent, so the wait itself is not offered"
    );

    let item = open_item(&service, "an item that stays open").await;
    let wait = wait_of(&service, &me, &item).await;

    let before = call(tools.as_ref(), STATUS, json!({}))
        .await
        .expect("the read answers");
    assert_eq!(rows(&before).len(), 1, "{before}");
    let row = &rows(&before)[0];
    assert_eq!(row["wait_id"], json!(wait.wait_id));
    assert_eq!(row["item_id"], item["id"]);
    assert_eq!(row["until"], json!("closed"));
    assert_eq!(row["state"], json!("waiting"));
    assert_eq!(row["waiter_wake"], json!("not_owed"));
    assert_eq!(row["owner_wake"], json!("not_owed"));
    assert_eq!(
        keys(row),
        vec![
            "created_at",
            "deadline_at",
            "item_id",
            "owner_wake",
            "state",
            "until",
            "wait_id",
            "waiter_wake",
        ],
        "a waiting wait's row holds these facts and nothing else: {row}"
    );
    let owed_only = call(tools.as_ref(), STATUS, json!({ "owed_only": true }))
        .await
        .expect("the read answers");
    assert!(
        rows(&owed_only).is_empty(),
        "nothing is owed yet: {owed_only}"
    );

    pass_the_deadline(&store, &wait).await;

    for args in [
        json!({}),
        json!({ "owed_only": true }),
        json!({ "wait_id": wait.wait_id }),
    ] {
        let after = call(tools.as_ref(), STATUS, args.clone())
            .await
            .expect("the read answers");
        assert_eq!(rows(&after).len(), 1, "{args}: {after}");
        let row = &rows(&after)[0];
        assert_eq!(row["wait_id"], json!(wait.wait_id), "{args}");
        assert_eq!(row["state"], json!("timed_out"), "{args}: {row}");
        assert_eq!(row["waiter_wake"], json!("owed"), "{args}: {row}");
        assert!(row["ended_at"].is_string(), "{args}: {row}");
        assert_eq!(after["truncated"], json!(false), "{args}: {after}");
    }
}

/// A wait of another agent is not the caller's to read. It is in no list of
/// the caller's, and asked for by its id it answers exactly as a wait that
/// does not exist: the refusal a store that never held the wait gives, byte
/// for byte. An agent cannot name whose waits it reads.
#[tokio::test]
async fn another_agents_wait_reads_exactly_as_a_wait_that_does_not_exist() {
    let store = store();
    let service = service(&store);
    let owner_of_the_wait = session(0xb1);
    let other = session(0xb2);
    let item = open_item(&service, "an item one agent waits for").await;
    let wait = wait_of(&service, &owner_of_the_wait, &item).await;
    pass_the_deadline(&store, &wait).await;
    let others_tools = tools_of(&service, &other);

    let listed = call(others_tools.as_ref(), STATUS, json!({}))
        .await
        .expect("the read answers");
    assert!(
        rows(&listed).is_empty(),
        "another agent's wait is not listed: {listed}"
    );
    let listed = call(others_tools.as_ref(), STATUS, json!({ "id": item["id"] }))
        .await
        .expect("the read answers");
    assert!(rows(&listed).is_empty(), "not by its item either: {listed}");

    let by_id = call(
        others_tools.as_ref(),
        STATUS,
        json!({ "wait_id": wait.wait_id }),
    )
    .await
    .expect_err("another agent's wait is not read by its id");
    // The same question where the wait never existed: a store of the same
    // scope that holds no wait.
    let empty = self::store();
    let nowhere = tools_of(&self::service(&empty), &other);
    let unknown = call(nowhere.as_ref(), STATUS, json!({ "wait_id": wait.wait_id }))
        .await
        .expect_err("a wait that does not exist is not read");
    assert_eq!(
        format!("{by_id:?}"),
        format!("{unknown:?}"),
        "another agent's wait answers as a wait that does not exist"
    );
    assert!(
        !format!("{by_id:?}").contains(&owner_of_the_wait.to_string()),
        "the refusal names nobody: {by_id:?}"
    );

    // Its own agent reads it.
    let own = call(
        tools_of(&service, &owner_of_the_wait).as_ref(),
        STATUS,
        json!({ "wait_id": wait.wait_id }),
    )
    .await
    .expect("the waiter reads its own wait");
    assert_eq!(rows(&own).len(), 1, "{own}");

    // Whose waits are read is the calling session, never a value of the call.
    let named = call(
        others_tools.as_ref(),
        STATUS,
        json!({ "waiter": { "kind": "session", "session_id": owner_of_the_wait } }),
    )
    .await;
    match named {
        Err(ToolError::InvalidArguments { name, reason })
            if name == STATUS && reason.contains("calling session") => {}
        other => panic!("a named waiter is refused as invalid arguments: {other:?}"),
    }
}

/// An owed wake reads as delivered once a host delivered it, exactly once:
/// the second report changes nothing. A wait that ended and owes nothing is
/// no longer in the list of waits that wait or owe; it is read by its id.
#[tokio::test]
async fn an_owed_wake_reads_as_delivered_once_it_was_delivered() {
    let store = store();
    let service = service(&store);
    let me = session(0xc1);
    let tools = tools_of(&service, &me);
    let item = open_item(&service, "an item that stays open").await;
    let wait = wait_of(&service, &me, &item).await;
    pass_the_deadline(&store, &wait).await;
    let by_id = json!({ "wait_id": wait.wait_id });
    let owed = call(tools.as_ref(), STATUS, by_id.clone())
        .await
        .expect("the read answers");
    assert_eq!(rows(&owed)[0]["waiter_wake"], json!("owed"), "{owed}");

    let host = WorkWaitHost::new(Arc::clone(&store));
    let first = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the delivery report");
    assert_eq!(first, WorkWaitWakeDeliveryOutcome::Recorded);
    let delivered = call(tools.as_ref(), STATUS, by_id.clone())
        .await
        .expect("the read answers");
    assert_eq!(rows(&delivered).len(), 1, "{delivered}");
    assert_eq!(
        rows(&delivered)[0]["waiter_wake"],
        json!("delivered"),
        "{delivered}"
    );
    assert_eq!(rows(&delivered)[0]["state"], json!("timed_out"));

    let second = host
        .record_wake_delivered(
            &wait.realm_id,
            &wait.namespace,
            &wait.wait_id,
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the delivery report");
    assert_eq!(second, WorkWaitWakeDeliveryOutcome::AlreadyDelivered);
    let again = call(tools.as_ref(), STATUS, by_id)
        .await
        .expect("the read answers");
    assert_eq!(again, delivered, "a second report changes nothing");

    for args in [json!({}), json!({ "owed_only": true })] {
        let listed = call(tools.as_ref(), STATUS, args.clone())
            .await
            .expect("the read answers");
        assert!(
            rows(&listed).is_empty(),
            "{args}: a wait that ended and owes nothing is read by its id: {listed}"
        );
    }
}

/// A mob member is not a session: tools bound to its owner key read the
/// waits whose waiter is that owner, and a session's tools do not.
#[tokio::test]
async fn tools_bound_to_an_owner_read_that_owners_waits() {
    let store = store();
    let service = service(&store);
    let member = WorkOwnerKey::mob_agent("status-mob", "status-member").expect("owner key");
    let item = open_item(&service, "an item a member waits for").await;
    let request: OpenWorkWaitRequest = serde_json::from_value(json!({
        "id": item["id"],
        "until": "closed",
        "deadline_at": Utc::now() + Duration::hours(1),
        "waiter": { "kind": "owner", "owner_key": member },
    }))
    .expect("wait request");
    let wait = service.open_wait(request).await.expect("open the wait");

    let members_tools: Arc<dyn AgentToolDispatcher> =
        Arc::new(CurrentSessionWorkGraphToolDispatcher::for_owner(
            Arc::new(WorkGraphToolSurface::new(service.clone())),
            member,
        ));
    let own = call(members_tools.as_ref(), STATUS, json!({}))
        .await
        .expect("the read answers");
    assert_eq!(rows(&own).len(), 1, "{own}");
    assert_eq!(rows(&own)[0]["wait_id"], json!(wait.wait_id));

    let a_session = tools_of(&service, &session(0xd1));
    let other = call(a_session.as_ref(), STATUS, json!({}))
        .await
        .expect("the read answers");
    assert!(rows(&other).is_empty(), "{other}");
}

/// A caller that is not an agent names whose waits it reads: the raw tool
/// takes the waiter as a required argument, as the raw wait does.
#[tokio::test]
async fn the_raw_tool_takes_the_waiter_as_an_argument() {
    let store = store();
    let service = service(&store);
    let waiter = session(0xe1);
    let item = open_item(&service, "an item that stays open").await;
    let wait = wait_of(&service, &waiter, &item).await;

    let answer = handle_unscoped_workgraph_tools_call(
        &service,
        STATUS,
        &json!({ "waiter": { "kind": "session", "session_id": waiter } }),
    )
    .await
    .expect("the raw read answers");
    assert_eq!(rows(&answer).len(), 1, "{answer}");
    assert_eq!(rows(&answer)[0]["wait_id"], json!(wait.wait_id));

    handle_unscoped_workgraph_tools_call(&service, STATUS, &json!({}))
        .await
        .expect_err("the raw read names its waiter");
}
