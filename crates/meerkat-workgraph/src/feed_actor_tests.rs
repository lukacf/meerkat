//! The actor of a WorkGraph event and the two feed filters of
//! `workgraph_events`, through the tool surface as an agent's call reaches
//! it: with the runtime identity of its session in the dispatch context and
//! the host's session resolver on the service.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, SessionId, ToolDispatchContext};
use serde_json::{Value, json};

use crate::types::{
    AttentionListRequest, ClaimWorkItemRequest, ObserveReadinessRequest, WorkAttentionBinding,
    WorkAttentionBindingId, WorkEdge, WorkGraphEvent, WorkItem, WorkItemFilter, WorkItemId,
    WorkNamespace, WorkOwnerKey,
};
use crate::{
    AttentionTargetRealmResolver, CreateWorkItemRequest, MemoryWorkGraphStore,
    SqliteWorkGraphStore, WorkGraphError, WorkGraphEventFilter, WorkGraphEventRecord,
    WorkGraphFeedFilter, WorkGraphNamespaceRead, WorkGraphService, WorkGraphStore,
    WorkGraphStoreKind, WorkGraphToolSurface,
};

const MOB: &str = "feed-mob";
const SESSION_A: &str = "019e63c2-0000-7000-8000-0000000000a1";
const SESSION_B: &str = "019e63c2-0000-7000-8000-0000000000b1";
const SESSION_PLAIN: &str = "019e63c2-0000-7000-8000-0000000000c1";

/// The host's answer for a session: the member whose session it is.
struct Members(BTreeMap<String, WorkOwnerKey>);

#[async_trait]
impl AttentionTargetRealmResolver for Members {
    async fn member_owner_key_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
        Ok(self.0.get(&session_id.to_string()).cloned())
    }
}

fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent(MOB, name).expect("member key")
}

fn key_json(key: &WorkOwnerKey) -> Value {
    serde_json::to_value(key).expect("owner key json")
}

fn plain_session_key() -> Value {
    key_json(&WorkOwnerKey::session(SESSION_PLAIN).expect("session key"))
}

fn context(session: &str) -> ToolDispatchContext {
    ToolDispatchContext::default()
        .with_runtime_identity(SessionId::parse(session).expect("session id"), None)
}

/// One tool call as the session `session` (or with no runtime identity),
/// answered or refused.
async fn try_call(
    surface: &WorkGraphToolSurface,
    session: Option<&str>,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let view = ToolCallView {
        id: "feed-call",
        name,
        args: &raw,
    };
    let outcome = match session {
        Some(session) => surface.dispatch_with_context(view, &context(session)).await,
        None => surface.dispatch(view).await,
    }
    .map_err(|error| format!("{error:?}"))?;
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("tool result json"))
}

async fn call(
    surface: &WorkGraphToolSurface,
    session: Option<&str>,
    name: &str,
    args: Value,
) -> Value {
    try_call(surface, session, name, args.clone())
        .await
        .unwrap_or_else(|error| panic!("{name} {args}: {error}"))
}

/// What a write's answer says of the item it wrote. A write through the
/// tool surface answers its receipt, and a call that asks for the whole
/// answer gets the item; both hold the item's id, revision and status.
fn written(result: &Value) -> &Value {
    if result["receipt"].is_object() {
        &result["receipt"]
    } else {
        &result["item"]
    }
}

fn item_id(result: &Value) -> String {
    written(result)["id"].as_str().expect("item id").to_string()
}

fn revision(result: &Value) -> u64 {
    written(result)["revision"].as_u64().expect("item revision")
}

/// The key of the owner a write's answer names: a receipt names the owner
/// by its kind and id, the whole item by its key.
fn owner_key(result: &Value) -> Value {
    if result["receipt"].is_object() {
        let owner = &result["receipt"]["owner"];
        json!({ "kind": owner["kind"], "id": owner["id"] })
    } else {
        result["item"]["owner"]["key"].clone()
    }
}

/// The events of one `workgraph_events` call.
fn events_of(page: &Value) -> Vec<Value> {
    page["events"].as_array().expect("events").clone()
}

/// What a row says about one event: its item (`-` for none), its kind and
/// its actor's id (`-` for none).
fn told(event: &Value) -> (String, String, String) {
    (
        event["item_id"].as_str().unwrap_or("-").to_string(),
        event["kind"].as_str().expect("event kind").to_string(),
        event["actor"]["id"].as_str().unwrap_or("-").to_string(),
    )
}

/// The scene every row reads, with its facts by name.
struct Scene {
    surface: WorkGraphToolSurface,
    /// The host's own service value, bound to no caller.
    service: WorkGraphService,
    a_item: String,
    b_item: String,
    plain_item: String,
    plain_revision: u64,
    host_item: String,
    _dir: Option<tempfile::TempDir>,
}

/// Members `a` and `b`, a session that is no member's and the host's own
/// service value write to one ledger:
/// 1. `a` creates an item labelled `x`;
/// 2. `a` retitles it, with a foreign `actor` among the arguments;
/// 3. `b` creates an item labelled `y`;
/// 4. the plain session creates an item with no label;
/// 5. the host's service value, bound to no caller, creates one labelled `x`;
/// 6. `a` links its item to `b`'s (an event with no item);
/// 7. `a` relabels its item from `x` to `y`.
async fn scene(sqlite: bool) -> Scene {
    let (store, dir): (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) = if sqlite {
        let dir = tempfile::tempdir().expect("temp dir");
        let store =
            SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3")).expect("open store");
        (Arc::new(store), Some(dir))
    } else {
        (Arc::new(MemoryWorkGraphStore::new()), None)
    };
    let members = Members(BTreeMap::from([
        (SESSION_A.to_string(), member("a")),
        (SESSION_B.to_string(), member("b")),
    ]));
    let service = WorkGraphService::new(store).with_attention_realm_resolver(Arc::new(members));
    let surface = WorkGraphToolSurface::new(service.clone());

    let created_a = call(
        &surface,
        Some(SESSION_A),
        "workgraph_create",
        json!({ "title": "a's item", "labels": ["x"] }),
    )
    .await;
    let a_item = item_id(&created_a);
    let retitled_a = call(
        &surface,
        Some(SESSION_A),
        "workgraph_update",
        json!({
            "id": a_item,
            "expected_revision": revision(&created_a),
            "title": "a's item, retitled",
            "actor": key_json(&member("b")),
        }),
    )
    .await;
    let created_b = call(
        &surface,
        Some(SESSION_B),
        "workgraph_create",
        json!({ "title": "b's item", "labels": ["y"] }),
    )
    .await;
    let b_item = item_id(&created_b);
    let created_plain = call(
        &surface,
        Some(SESSION_PLAIN),
        "workgraph_create",
        json!({ "title": "the plain session's item" }),
    )
    .await;
    let host_item = service
        .create(CreateWorkItemRequest {
            title: "the host's item".to_string(),
            labels: BTreeSet::from(["x".to_string()]),
            ..Default::default()
        })
        .await
        .expect("the host's own create")
        .id
        .as_str()
        .to_string();
    call(
        &surface,
        Some(SESSION_A),
        "workgraph_link",
        json!({ "kind": "related", "from_id": a_item, "to_id": b_item }),
    )
    .await;
    call(
        &surface,
        Some(SESSION_A),
        "workgraph_update",
        json!({
            "id": a_item,
            "expected_revision": revision(&retitled_a),
            "labels": ["y"],
        }),
    )
    .await;

    Scene {
        surface,
        service,
        a_item,
        b_item,
        plain_item: item_id(&created_plain),
        plain_revision: revision(&created_plain),
        host_item,
        _dir: dir,
    }
}

/// Every event names the host's key of the caller that wrote it: a member's
/// key for a member's session, the session's own key for a session that is
/// no member's, and no actor for a write the host's service value made with
/// no caller bound. An `actor` among a call's arguments changes nothing.
#[tokio::test]
async fn every_event_names_the_hosts_key_of_its_writer() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let events = events_of(&call(&scene.surface, None, "workgraph_events", json!({})).await);
        let a = key_json(&member("a"));
        let b = key_json(&member("b"));
        let mut read = 0;
        for event in &events {
            let item = event["item_id"].as_str();
            let expected = if item == Some(scene.a_item.as_str()) {
                Some(&a)
            } else if item == Some(scene.b_item.as_str()) {
                Some(&b)
            } else if item == Some(scene.plain_item.as_str()) {
                None
            } else if item == Some(scene.host_item.as_str()) {
                assert!(
                    event.get("actor").is_none(),
                    "sqlite={sqlite}: an event of a write with no caller bound has no actor: \
                     {event}"
                );
                read += 1;
                continue;
            } else {
                // The link: an event with no item, written by `a`.
                assert_eq!(event["kind"], json!("linked"), "sqlite={sqlite}: {event}");
                Some(&a)
            };
            let expected = expected.cloned().unwrap_or_else(plain_session_key);
            assert_eq!(
                event["actor"], expected,
                "sqlite={sqlite}: an event names the host's key of the caller that wrote it: \
                 {event}"
            );
            read += 1;
        }
        assert!(
            read >= 7,
            "sqlite={sqlite}: the scene's seven writes are all read: {:?}",
            events.iter().map(told).collect::<Vec<_>>()
        );
    }
}

/// `exclude_own` leaves out the events the caller itself wrote and keeps
/// everyone else's, the ones with no actor included. The filter is part of
/// the read: a page of one is full, says that more follow, and its
/// continuation walks the same events as the whole read.
#[tokio::test]
async fn the_feed_without_the_callers_own_events_is_paged_whole() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let whole = events_of(
            &call(
                &scene.surface,
                Some(SESSION_A),
                "workgraph_events",
                json!({ "exclude_own": true }),
            )
            .await,
        );
        let items: BTreeSet<String> = whole.iter().map(|event| told(event).0).collect();
        assert_eq!(
            items,
            BTreeSet::from([
                scene.b_item.clone(),
                scene.plain_item.clone(),
                scene.host_item.clone()
            ]),
            "sqlite={sqlite}: a's feed without its own events holds the others' and the one \
             with no actor, and none of a's: {:?}",
            whole.iter().map(told).collect::<Vec<_>>()
        );

        // The same feed, one event a page.
        let mut paged = Vec::new();
        let mut after_seq: Option<i64> = None;
        loop {
            let mut args = json!({ "exclude_own": true, "limit": 1 });
            if let Some(after_seq) = after_seq {
                args["after_seq"] = json!(after_seq);
            }
            let page = call(&scene.surface, Some(SESSION_A), "workgraph_events", args).await;
            let events = events_of(&page);
            let more = page["truncated"] == json!(true);
            if more {
                assert_eq!(
                    events.len(),
                    1,
                    "sqlite={sqlite}: a page that says more follow is full: {page}"
                );
                assert_eq!(
                    page["next_after_seq"], events[0]["seq"],
                    "sqlite={sqlite}: the continuation is the last event returned: {page}"
                );
            }
            paged.extend(events);
            if !more {
                break;
            }
            after_seq = page["next_after_seq"].as_i64();
            assert!(paged.len() <= whole.len(), "sqlite={sqlite}: the walk ends");
        }
        assert_eq!(
            paged
                .iter()
                .map(|event| event["seq"].clone())
                .collect::<Vec<_>>(),
            whole
                .iter()
                .map(|event| event["seq"].clone())
                .collect::<Vec<_>>(),
            "sqlite={sqlite}: the paged walk reads the same events as the whole read"
        );

        // Whose events are left out is the host's fact, not an argument.
        let as_named = events_of(
            &call(
                &scene.surface,
                Some(SESSION_A),
                "workgraph_events",
                json!({ "exclude_actor": key_json(&member("b")) }),
            )
            .await,
        );
        assert!(
            as_named.iter().any(|event| told(event).0 == scene.b_item),
            "sqlite={sqlite}: an actor named in the arguments leaves nobody's events out: {:?}",
            as_named.iter().map(told).collect::<Vec<_>>()
        );
    }
}

/// `labels` keeps the events of items that carried every named label before
/// the event or after it: the event that takes a label off an item is in the
/// old label's feed, so its follower sees the item leave, and in the new
/// label's; the item's later events are in the new label's feed only. An
/// event with no item is in no label's feed. Several labels are asked
/// together, and the feed composes with `exclude_own`.
#[tokio::test]
async fn the_label_feed_reads_the_labels_an_item_carried_at_the_event() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        // After the scene: `a` retitles its item, which now carries y only,
        // and `b` creates an item that carries x and z.
        let a_now = call(
            &scene.surface,
            Some(SESSION_A),
            "workgraph_get",
            json!({ "id": scene.a_item }),
        )
        .await;
        call(
            &scene.surface,
            Some(SESSION_A),
            "workgraph_update",
            json!({
                "id": scene.a_item,
                "expected_revision": revision(&a_now),
                "title": "a's item, under y",
            }),
        )
        .await;
        let both = item_id(
            &call(
                &scene.surface,
                Some(SESSION_B),
                "workgraph_create",
                json!({ "title": "b's item under x and z", "labels": ["x", "z"] }),
            )
            .await,
        );

        let feed = |session: &'static str, args: Value| {
            let surface = &scene.surface;
            async move {
                events_of(&call(surface, Some(session), "workgraph_events", args).await)
                    .iter()
                    .map(|event| {
                        let (item, kind, _) = told(event);
                        (item, kind)
                    })
                    .collect::<Vec<_>>()
            }
        };
        let item_event = |item: &String, kind: &str| (item.clone(), kind.to_string());
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["x"] })).await,
            vec![
                item_event(&scene.a_item, "created"),
                item_event(&scene.a_item, "updated"),
                item_event(&scene.host_item, "created"),
                item_event(&scene.a_item, "updated"),
                item_event(&both, "created"),
            ],
            "sqlite={sqlite}: the x feed holds the events of items that carried x before or \
             after them: a's item up to and including the update that took x off, and not its \
             later retitling"
        );
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["y"] })).await,
            vec![
                item_event(&scene.b_item, "created"),
                item_event(&scene.a_item, "updated"),
                item_event(&scene.a_item, "updated"),
            ],
            "sqlite={sqlite}: the y feed holds b's item and a's item from its relabelling on"
        );
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["x", "z"] })).await,
            vec![item_event(&both, "created")],
            "sqlite={sqlite}: two labels keep the events of items that carried both"
        );
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["x", "y"] })).await,
            Vec::new(),
            "sqlite={sqlite}: an item that carried x before an event and y after it carried \
             both at neither side"
        );
        assert_eq!(
            feed(SESSION_A, json!({ "labels": ["x"], "exclude_own": true })).await,
            vec![
                item_event(&scene.host_item, "created"),
                item_event(&both, "created"),
            ],
            "sqlite={sqlite}: a's x feed without its own events"
        );

        // An item that still carries a label when it closes: its close is
        // in that label's feed.
        let both_now = call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_get",
            json!({ "id": both }),
        )
        .await;
        call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_close",
            json!({
                "id": both,
                "expected_revision": revision(&both_now),
                "status": "cancelled",
            }),
        )
        .await;
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["x", "z"] })).await,
            vec![item_event(&both, "created"), item_event(&both, "closed")],
            "sqlite={sqlite}: the close of an item that still carries its labels is in their \
             feed"
        );
        assert_eq!(
            feed(SESSION_B, json!({ "labels": ["x"] }))
                .await
                .last()
                .cloned(),
            Some(item_event(&both, "closed")),
            "sqlite={sqlite}: and it is the last event of the x feed, after a's item left it"
        );
    }
}

/// `exclude_own` asks for the caller's own events to be left out, so a call
/// with no caller is refused: it is never answered with every event.
#[tokio::test]
async fn the_feed_without_own_events_is_refused_to_a_call_with_no_caller() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let refused = try_call(
            &scene.surface,
            None,
            "workgraph_events",
            json!({ "exclude_own": true }),
        )
        .await;
        assert!(
            refused.is_err(),
            "sqlite={sqlite}: exclude_own with no caller is refused: {refused:?}"
        );
        let plain = events_of(&call(&scene.surface, None, "workgraph_events", json!({})).await);
        assert!(
            plain.len() >= 7,
            "sqlite={sqlite}: the same call without exclude_own is answered"
        );
    }
}

/// A host whose answer for a session fails, and how often it was asked.
struct FailingMembers(AtomicUsize);

#[async_trait]
impl AttentionTargetRealmResolver for FailingMembers {
    async fn member_owner_key_for_session(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(WorkGraphError::Store(
            "the host cannot say whose session this is".to_string(),
        ))
    }
}

/// A host that cannot say who the caller is refuses only what depends on the
/// caller: a write (its events name it) and a feed without the caller's own
/// events. A read that depends on no caller is answered, and the host is not
/// asked for it.
#[tokio::test]
async fn an_unresolved_caller_refuses_only_what_depends_on_the_caller() {
    for sqlite in [false, true] {
        let (store, _dir): (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) = if sqlite {
            let dir = tempfile::tempdir().expect("temp dir");
            let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open store");
            (Arc::new(store), Some(dir))
        } else {
            (Arc::new(MemoryWorkGraphStore::new()), None)
        };
        let members = Arc::new(FailingMembers(AtomicUsize::new(0)));
        let service = WorkGraphService::new(store).with_attention_realm_resolver(members.clone());
        let surface = WorkGraphToolSurface::new(service.clone());
        let item = service
            .create(CreateWorkItemRequest {
                title: "the host's item".to_string(),
                ..Default::default()
            })
            .await
            .expect("the host's own create");

        for (name, args) in [
            ("workgraph_get", json!({ "id": item.id.as_str() })),
            ("workgraph_list", json!({})),
            ("workgraph_ready", json!({})),
            ("workgraph_snapshot", json!({})),
            ("workgraph_events", json!({})),
            ("workgraph_events", json!({ "exclude_own": false })),
        ] {
            let answered = try_call(&surface, Some(SESSION_A), name, args.clone()).await;
            assert!(
                answered.is_ok(),
                "sqlite={sqlite}: {name} {args} depends on no caller and is answered: \
                 {answered:?}"
            );
        }
        assert_eq!(
            members.0.load(Ordering::SeqCst),
            0,
            "sqlite={sqlite}: the host is not asked whose session it is for those reads"
        );

        for (name, args) in [
            ("workgraph_create", json!({ "title": "a's item" })),
            (
                "workgraph_update",
                json!({
                    "id": item.id.as_str(),
                    "expected_revision": item.revision,
                    "title": "retitled",
                }),
            ),
            ("workgraph_events", json!({ "exclude_own": true })),
        ] {
            let refused = try_call(&surface, Some(SESSION_A), name, args.clone()).await;
            assert!(
                refused.is_err(),
                "sqlite={sqlite}: {name} {args} depends on the caller and is refused: \
                 {refused:?}"
            );
        }
        let events = events_of(&call(&surface, None, "workgraph_events", json!({})).await);
        assert_eq!(
            events.iter().map(told).collect::<Vec<_>>(),
            vec![(
                item.id.as_str().to_string(),
                "created".to_string(),
                "-".to_string()
            )],
            "sqlite={sqlite}: a refused write wrote nothing"
        );
    }
}

/// A surface a host built for one agent states that agent as its caller
/// ([`WorkGraphToolSurface::with_caller`]). A call it dispatches for a
/// session is then that caller's and the host's resolver is asked nothing.
/// The resolver of this row cannot say whose session it is: on a surface
/// that states no caller it refuses every call that depends on the caller,
/// and on the stating surface over the same service those calls are
/// answered. Their events name the stated caller, in whichever session the
/// call is dispatched, and the feed without the caller's own events leaves
/// them out. A dispatch with no session acts for no caller, as on any
/// surface.
#[tokio::test]
async fn a_surface_that_states_its_caller_asks_the_host_nothing() {
    for sqlite in [false, true] {
        let (store, _dir): (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) = if sqlite {
            let dir = tempfile::tempdir().expect("temp dir");
            let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open store");
            (Arc::new(store), Some(dir))
        } else {
            (Arc::new(MemoryWorkGraphStore::new()), None)
        };
        let members = Arc::new(FailingMembers(AtomicUsize::new(0)));
        let service = WorkGraphService::new(store).with_attention_realm_resolver(members.clone());
        let stating = WorkGraphToolSurface::new(service.clone()).with_caller(member("a"));
        let a = member("a").id;

        let made = call(
            &stating,
            Some(SESSION_A),
            "workgraph_create",
            json!({ "title": "a's item" }),
        )
        .await;
        let a_item = item_id(&made);
        // Another session's dispatch through the same surface is the stated
        // caller's too: the surface is one agent's, whatever session it has.
        call(
            &stating,
            Some(SESSION_B),
            "workgraph_update",
            json!({
                "id": a_item,
                "expected_revision": revision(&made),
                "title": "a's item, retitled",
            }),
        )
        .await;
        // No session: no caller.
        let unbound = call(
            &stating,
            None,
            "workgraph_create",
            json!({ "title": "nobody's item" }),
        )
        .await;
        let unbound_item = item_id(&unbound);

        let events =
            events_of(&call(&stating, Some(SESSION_A), "workgraph_events", json!({})).await);
        let told_of = |item: &str| -> Vec<String> {
            events
                .iter()
                .map(told)
                .filter(|(of, _, _)| of == item)
                .map(|(_, _, actor)| actor)
                .collect()
        };
        assert_eq!(
            told_of(&a_item),
            vec![a.clone(), a.clone()],
            "sqlite={sqlite}: both writes name the stated caller as their actor: {:?}",
            events.iter().map(told).collect::<Vec<_>>()
        );
        assert_eq!(
            told_of(&unbound_item),
            vec!["-".to_string()],
            "sqlite={sqlite}: a dispatch with no session acts for no caller: {:?}",
            events.iter().map(told).collect::<Vec<_>>()
        );

        let without_own = events_of(
            &call(
                &stating,
                Some(SESSION_A),
                "workgraph_events",
                json!({ "exclude_own": true }),
            )
            .await,
        );
        assert_eq!(
            without_own
                .iter()
                .map(|event| told(event).0)
                .collect::<Vec<_>>(),
            vec![unbound_item.clone()],
            "sqlite={sqlite}: the feed without the caller's own events leaves the stated \
             caller's writes out and keeps the one with no actor"
        );
        assert_eq!(
            members.0.load(Ordering::SeqCst),
            0,
            "sqlite={sqlite}: the host is not asked whose session it is on a surface that \
             states its caller"
        );

        // The same service on a surface that states no caller: the host is
        // asked, and what depends on the caller is refused.
        let asking = WorkGraphToolSurface::new(service.clone());
        let refused = try_call(
            &asking,
            Some(SESSION_A),
            "workgraph_create",
            json!({ "title": "refused" }),
        )
        .await;
        assert!(
            refused.is_err(),
            "sqlite={sqlite}: a surface that states no caller asks the host, which cannot \
             answer: {refused:?}"
        );
        assert_eq!(
            members.0.load(Ordering::SeqCst),
            1,
            "sqlite={sqlite}: the host is asked once for that call"
        );
    }
}

/// With audiences judged per caller every call is bound to a caller, the
/// reads that depend on no caller included. A surface that states its
/// caller is judged as that caller for them, by the host's membership
/// source, without a question to the resolver: it is given the item kept
/// for the audience the source admits it to, and a surface that states a
/// caller outside the audience is given nothing of the item.
#[tokio::test]
async fn a_surface_that_states_its_caller_is_judged_by_that_callers_audiences() {
    /// Admits `a` to the audience and nobody else.
    struct OnlyA(crate::WorkAudience);

    #[async_trait]
    impl crate::WorkGraphAudienceMembership for OnlyA {
        async fn grant_for(
            &self,
            caller: &WorkOwnerKey,
        ) -> Result<crate::WorkGraphAudienceGrant, WorkGraphError> {
            Ok(crate::WorkGraphAudienceGrant::member_of(
                (*caller == member("a")).then(|| self.0.clone()),
            ))
        }
    }

    const TITLE: &str = "kept for the reviewers";
    for sqlite in [false, true] {
        let (store, _dir): (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) = if sqlite {
            let dir = tempfile::tempdir().expect("temp dir");
            let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open store");
            (Arc::new(store), Some(dir))
        } else {
            (Arc::new(MemoryWorkGraphStore::new()), None)
        };
        store
            .opt_into_named_audiences()
            .await
            .expect("enable audiences");
        let audience = crate::WorkAudience::new("reviewers").expect("valid audience");
        let members = Arc::new(FailingMembers(AtomicUsize::new(0)));
        let host = WorkGraphService::new(store);
        let kept = host.clone().with_audience_grant(
            crate::WorkGraphAudienceGrant::host().assigning([audience.clone()]),
        );
        let item = kept
            .create(CreateWorkItemRequest {
                title: TITLE.to_string(),
                ..Default::default()
            })
            .await
            .expect("the host's own create");
        kept.set_audience(
            None,
            None,
            item.id.clone(),
            item.revision,
            Some(audience.clone()),
        )
        .await
        .expect("the host keeps the item for the audience");

        let judged = host
            .with_audience_membership(Arc::new(OnlyA(audience.clone())))
            .with_attention_realm_resolver(members.clone());
        let inside = WorkGraphToolSurface::new(judged.clone()).with_caller(member("a"));
        let outside = WorkGraphToolSurface::new(judged).with_caller(member("b"));
        for (name, args) in [
            ("workgraph_get", json!({ "id": item.id.as_str() })),
            ("workgraph_list", json!({})),
            ("workgraph_ready", json!({})),
            ("workgraph_snapshot", json!({})),
        ] {
            let given = try_call(&inside, Some(SESSION_A), name, args.clone()).await;
            assert!(
                given
                    .as_ref()
                    .is_ok_and(|given| given.to_string().contains(TITLE)),
                "sqlite={sqlite}: {name} gives the stated caller in the audience the item \
                 kept for it: {given:?}"
            );
            let withheld = try_call(&outside, Some(SESSION_B), name, args.clone()).await;
            assert!(
                !format!("{withheld:?}").contains(TITLE),
                "sqlite={sqlite}: {name} gives the stated caller outside the audience \
                 nothing of the item: {withheld:?}"
            );
        }
        assert_eq!(
            members.0.load(Ordering::SeqCst),
            0,
            "sqlite={sqlite}: the host is not asked whose session it is for a read on a \
             surface that states its caller"
        );
    }
}

/// Binding a caller leaves a claim's owner to the call: the item is claimed
/// for the owner the call names, and the claim's event names the caller the
/// host bound as its actor.
#[tokio::test]
async fn a_claim_under_a_bound_caller_keeps_the_owner_the_call_names() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let owner = json!({ "kind": "agent", "id": "example/logistics-agent" });
        let claimed = call(
            &scene.surface,
            Some(SESSION_A),
            "workgraph_claim",
            json!({
                "id": scene.plain_item,
                "expected_revision": scene.plain_revision,
                "owner": { "key": owner },
            }),
        )
        .await;
        assert_eq!(
            owner_key(&claimed),
            owner,
            "sqlite={sqlite}: the item is claimed for the owner the call names: {claimed}"
        );
        let events = events_of(&call(&scene.surface, None, "workgraph_events", json!({})).await);
        let claim = events
            .iter()
            .find(|event| event["kind"] == json!("claimed"))
            .unwrap_or_else(|| {
                panic!(
                    "sqlite={sqlite}: the claim wrote an event: {:?}",
                    events.iter().map(told).collect::<Vec<_>>()
                )
            });
        assert_eq!(
            claim["actor"],
            key_json(&member("a")),
            "sqlite={sqlite}: the claim's event names the bound caller as its actor: {claim}"
        );
    }
}

/// An event a store builds inside its own transaction names the bound caller
/// as every other event does: the parent that a failed child ends when a
/// member's call reaches it, and the readiness observation of a service
/// value the host bound to a caller.
#[tokio::test]
async fn an_event_the_store_builds_names_the_bound_caller() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let b = key_json(&member("b"));

        // a's parent takes a child's failure as its own; b's child of it fails.
        let parent = call(
            &scene.surface,
            Some(SESSION_A),
            "workgraph_create",
            json!({ "title": "a's parent", "failed_child_join_policy": "propagate" }),
        )
        .await;
        let parent_id = item_id(&parent);
        let child = call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_create",
            json!({ "title": "b's child" }),
        )
        .await;
        let child_id = item_id(&child);
        call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_link",
            json!({ "kind": "parent", "from_id": child_id, "to_id": parent_id }),
        )
        .await;
        let child_now = call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_get",
            json!({ "id": child_id }),
        )
        .await;
        call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_close",
            json!({
                "id": child_id,
                "expected_revision": revision(&child_now),
                "status": "failed",
            }),
        )
        .await;
        let parent_now = call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_get",
            json!({ "id": parent_id }),
        )
        .await;
        let ended = call(
            &scene.surface,
            Some(SESSION_B),
            "workgraph_claim",
            json!({
                "id": parent_id,
                "expected_revision": revision(&parent_now),
                "owner": { "key": b },
            }),
        )
        .await;
        assert_eq!(
            written(&ended)["status"],
            json!("failed"),
            "sqlite={sqlite}: the failed child ends its parent: {ended}"
        );

        // The host observes a time-gated item's readiness as `b`.
        let observed_at = Utc::now() + Duration::hours(1);
        let gated = scene
            .service
            .create(CreateWorkItemRequest {
                title: "a time-gated item".to_string(),
                not_before: Some(observed_at),
                ..Default::default()
            })
            .await
            .expect("the host's time-gated item");
        scene
            .service
            .for_caller(member("b"))
            .await
            .expect("a service value bound to b")
            .observe_readiness(ObserveReadinessRequest {
                id: gated.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: gated.revision,
                observed_at,
            })
            .await
            .expect("the readiness observation");

        let events = events_of(&call(&scene.surface, None, "workgraph_events", json!({})).await);
        let told_all = || events.iter().map(told).collect::<Vec<_>>();
        let ending = events
            .iter()
            .rev()
            .find(|event| event["item_id"].as_str() == Some(parent_id.as_str()))
            .unwrap_or_else(|| panic!("sqlite={sqlite}: the parent has events: {:?}", told_all()));
        assert_eq!(
            ending["payload"]["item"]["status"],
            json!("failed"),
            "sqlite={sqlite}: the parent's last event is its end: {ending}"
        );
        assert_eq!(
            ending["actor"], b,
            "sqlite={sqlite}: the parent's end names the caller whose call reached it: {ending}"
        );
        let observation = events
            .iter()
            .find(|event| event["kind"] == json!("readiness_observed"))
            .unwrap_or_else(|| {
                panic!(
                    "sqlite={sqlite}: the observation wrote an event: {:?}",
                    told_all()
                )
            });
        assert_eq!(
            observation["actor"], b,
            "sqlite={sqlite}: the observation names the bound caller: {observation}"
        );
    }
}

/// A store as an implementer outside this crate wrote it against the last
/// release: it overrides the three transitions a store builds events for
/// and the public event read, with the signatures and the filter members
/// that release has, and nothing newer. It keeps its
/// items in a bundled memory store and counts the calls of its overrides.
struct ReleasedStyleStore {
    inner: MemoryWorkGraphStore,
    claims: AtomicUsize,
    observations: AtomicUsize,
    joins: AtomicUsize,
}

impl ReleasedStyleStore {
    fn new() -> Self {
        Self {
            inner: MemoryWorkGraphStore::new(),
            claims: AtomicUsize::new(0),
            observations: AtomicUsize::new(0),
            joins: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl WorkGraphStore for ReleasedStyleStore {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Custom
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.inner.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn claim_item_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.claims.fetch_add(1, Ordering::SeqCst);
        self.inner
            .claim_item_atomically(realm_id, namespace, request, observed_at)
            .await
    }

    async fn observe_readiness_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.observations.fetch_add(1, Ordering::SeqCst);
        self.inner
            .observe_readiness_atomically(realm_id, namespace, request)
            .await
    }

    async fn reconcile_child_join_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent_id: &WorkItemId,
        expected_revision: u64,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.joins.fetch_add(1, Ordering::SeqCst);
        self.inner
            .reconcile_child_join_atomically(
                realm_id,
                namespace,
                parent_id,
                expected_revision,
                observed_at,
            )
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.inner
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.inner.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.inner.list_items(filter).await
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        self.inner.read_namespace_graph(realm_id, namespace).await
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        self.inner
            .read_namespace_snapshot(realm_id, namespace)
            .await
    }

    async fn insert_goal(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.inner
            .insert_goal(item, item_event, attention, attention_event)
            .await
    }

    async fn update_attention_cas(
        &self,
        attention: WorkAttentionBinding,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.inner
            .update_attention_cas(attention, expected_previous_revision, event)
            .await
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        self.inner
            .get_attention(realm_id, namespace, binding_id)
            .await
    }

    async fn list_attention(
        &self,
        filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.inner.list_attention(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.inner
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.inner.insert_edge(edge, event).await
    }

    async fn insert_edge_validated(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.inner.insert_edge_validated(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.inner.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.inner.list_events(filter).await
    }

    /// The public event read as a paging store of the last release wrote
    /// it: it builds the filter from the members that release had (the
    /// scope, the sequence to continue after, the limit), every one named
    /// and no rest, and applies no feed filter.
    async fn list_public_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.inner
            .list_public_events(WorkGraphEventFilter {
                realm_id: filter.realm_id,
                namespace: filter.namespace,
                all_namespaces: filter.all_namespaces,
                after_seq: filter.after_seq,
                limit: filter.limit,
            })
            .await
    }
}

/// A store written for the released methods records nothing beside its
/// events, so a read that needs what is recorded there is refused on it,
/// never answered in part: a label read (it would miss the event that took
/// the label off an item) and a read without the caller's own events. The
/// read that asks neither is answered, with every event as nobody's own.
#[tokio::test]
async fn a_feed_filter_is_refused_on_a_store_that_records_nothing_beside_its_events() {
    let store = Arc::new(ReleasedStyleStore::new());
    let members = Members(BTreeMap::from([(SESSION_A.to_string(), member("a"))]));
    let service =
        WorkGraphService::new(store.clone()).with_attention_realm_resolver(Arc::new(members));
    let surface = WorkGraphToolSurface::new(service.clone());
    for index in 0..3 {
        call(
            &surface,
            Some(SESSION_A),
            "workgraph_create",
            json!({ "title": format!("item {index}"), "labels": ["x"] }),
        )
        .await;
    }

    for asked in [
        json!({ "labels": ["x"] }),
        json!({ "exclude_own": true }),
        json!({ "labels": ["x"], "exclude_own": true }),
    ] {
        let refusal = try_call(&surface, Some(SESSION_A), "workgraph_events", asked.clone())
            .await
            .expect_err("a feed filter is refused on a store that records nothing");
        assert!(
            refusal.contains("does not support this operation"),
            "{asked}: the refusal is the store's typed one: {refusal}"
        );
    }
    let bound = service
        .for_caller(member("a"))
        .await
        .expect("a copy of the service for a");
    assert!(
        bound.caller().is_none(),
        "a store that records no writer has no view for a caller: the copy is bound to nobody"
    );
    for feed in [
        WorkGraphFeedFilter::default().with_labels(BTreeSet::from(["x".to_string()])),
        WorkGraphFeedFilter::default().excluding_own(true),
    ] {
        let typed = bound
            .events_page_in_feed(WorkGraphEventFilter::default(), &feed)
            .await;
        assert!(
            matches!(typed, Err(WorkGraphError::UnsupportedBackend(_))),
            "{feed:?}: the service's refusal is the unsupported-operation error: {typed:?}"
        );
    }

    let plain = call(&surface, Some(SESSION_A), "workgraph_events", json!({})).await;
    let events = events_of(&plain);
    assert_eq!(events.len(), 3, "the unfiltered read is answered: {plain}");
    assert!(
        events.iter().all(|event| event.get("actor").is_none()),
        "on this store every event is nobody's own: {plain}"
    );
    let page = bound
        .events_page_in_feed(
            WorkGraphEventFilter::default(),
            &WorkGraphFeedFilter::default(),
        )
        .await
        .expect("the unfiltered feed page");
    assert_eq!(page.events.len(), 3);
    assert!(
        page.events
            .iter()
            .all(|record| record.actor.is_none() && record.previous_labels.is_none()),
        "the typed page records nothing beside the events: {page:?}"
    );
}

/// A label feed is whole across a long stretch of other work: two events
/// under the label with more events between them than one read of the store
/// asks for. The first page holds the first and says that more follow, its
/// continuation finds the second, and nothing outside the label is returned.
#[tokio::test]
async fn a_label_feed_is_whole_across_a_long_stretch_of_other_events() {
    const BETWEEN: usize = 300;
    for sqlite in [false, true] {
        let (store, _dir): (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) = if sqlite {
            let dir = tempfile::tempdir().expect("temp dir");
            let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open store");
            (Arc::new(store), Some(dir))
        } else {
            (Arc::new(MemoryWorkGraphStore::new()), None)
        };
        let service = WorkGraphService::new(store);
        let surface = WorkGraphToolSurface::new(service.clone());
        let labelled = |title: &str, label: &str| CreateWorkItemRequest {
            title: title.to_string(),
            labels: BTreeSet::from([label.to_string()]),
            ..Default::default()
        };
        let first = service
            .create(labelled("the first under x", "x"))
            .await
            .expect("the first item under x");
        for index in 0..BETWEEN {
            service
                .create(labelled(&format!("other work {index}"), "y"))
                .await
                .expect("an item outside x");
        }
        let second = service
            .create(labelled("the second under x", "x"))
            .await
            .expect("the second item under x");

        let page_one = call(
            &surface,
            Some(SESSION_A),
            "workgraph_events",
            json!({ "labels": ["x"], "limit": 1 }),
        )
        .await;
        assert_eq!(
            events_of(&page_one)
                .iter()
                .map(|event| told(event).0)
                .collect::<Vec<_>>(),
            vec![first.id.as_str().to_string()],
            "sqlite={sqlite}: the first page holds the first event under x: {page_one}"
        );
        assert_eq!(
            page_one["truncated"],
            json!(true),
            "sqlite={sqlite}: the first page says more follow, {BETWEEN} events on: {page_one}"
        );
        let page_two = call(
            &surface,
            Some(SESSION_A),
            "workgraph_events",
            json!({ "labels": ["x"], "limit": 1, "after_seq": page_one["next_after_seq"] }),
        )
        .await;
        assert_eq!(
            events_of(&page_two)
                .iter()
                .map(|event| told(event).0)
                .collect::<Vec<_>>(),
            vec![second.id.as_str().to_string()],
            "sqlite={sqlite}: the continuation finds the second event under x: {page_two}"
        );
        assert_eq!(
            page_two["truncated"],
            json!(false),
            "sqlite={sqlite}: nothing under x follows the second: {page_two}"
        );

        let whole = events_of(
            &call(
                &surface,
                Some(SESSION_A),
                "workgraph_events",
                json!({ "labels": ["x"] }),
            )
            .await,
        );
        assert_eq!(
            whole.len(),
            2,
            "sqlite={sqlite}: the whole x feed is its two events"
        );
    }
}

/// A store written against the released methods compiles as it stands and
/// still serves: a claim, a parent's end and a readiness observation made
/// through the service reach its own overrides. Such a store has no
/// attributed face: it names no actor on any event, and a feed without the
/// caller's own events is refused on it, never answered with those events
/// left in.
#[tokio::test]
async fn a_store_written_for_the_released_methods_serves_and_names_no_actor_on_its_events() {
    let store = Arc::new(ReleasedStyleStore::new());
    let members = Members(BTreeMap::from([
        (SESSION_A.to_string(), member("a")),
        (SESSION_B.to_string(), member("b")),
    ]));
    let service =
        WorkGraphService::new(store.clone()).with_attention_realm_resolver(Arc::new(members));
    let surface = WorkGraphToolSurface::new(service.clone());
    let a = key_json(&member("a"));
    let b = key_json(&member("b"));
    assert!(
        store.attributed().is_none(),
        "a store that overrides none of the newer methods has no attributed face"
    );

    // A claim reaches the store's own override.
    let created = call(
        &surface,
        Some(SESSION_A),
        "workgraph_create",
        json!({ "title": "a's item" }),
    )
    .await;
    let claimed = call(
        &surface,
        Some(SESSION_A),
        "workgraph_claim",
        json!({
            "id": item_id(&created),
            "expected_revision": revision(&created),
            "owner": { "key": a },
        }),
    )
    .await;
    assert_eq!(owner_key(&claimed), a, "the claim is served: {claimed}");
    assert_eq!(
        store.claims.load(Ordering::SeqCst),
        1,
        "the claim reached the store's own override"
    );

    // A parent's end reaches the store's own override.
    let parent = call(
        &surface,
        Some(SESSION_A),
        "workgraph_create",
        json!({ "title": "a's parent", "failed_child_join_policy": "propagate" }),
    )
    .await;
    let parent_id = item_id(&parent);
    let child = call(
        &surface,
        Some(SESSION_B),
        "workgraph_create",
        json!({ "title": "b's child" }),
    )
    .await;
    let child_id = item_id(&child);
    call(
        &surface,
        Some(SESSION_B),
        "workgraph_link",
        json!({ "kind": "parent", "from_id": child_id, "to_id": parent_id }),
    )
    .await;
    let child_now = call(
        &surface,
        Some(SESSION_B),
        "workgraph_get",
        json!({ "id": child_id }),
    )
    .await;
    call(
        &surface,
        Some(SESSION_B),
        "workgraph_close",
        json!({
            "id": child_id,
            "expected_revision": revision(&child_now),
            "status": "failed",
        }),
    )
    .await;
    let parent_now = call(
        &surface,
        Some(SESSION_B),
        "workgraph_get",
        json!({ "id": parent_id }),
    )
    .await;
    let ended = call(
        &surface,
        Some(SESSION_B),
        "workgraph_claim",
        json!({
            "id": parent_id,
            "expected_revision": revision(&parent_now),
            "owner": { "key": b },
        }),
    )
    .await;
    assert_eq!(
        written(&ended)["status"],
        json!("failed"),
        "the failed child ends its parent: {ended}"
    );
    assert_eq!(
        store.joins.load(Ordering::SeqCst),
        1,
        "the parent's end reached the store's own override"
    );

    // A readiness observation reaches the store's own override.
    let observed_at = Utc::now() + Duration::hours(1);
    let gated = service
        .create(CreateWorkItemRequest {
            title: "a time-gated item".to_string(),
            not_before: Some(observed_at),
            ..Default::default()
        })
        .await
        .expect("the host's time-gated item");
    service
        .for_caller(member("b"))
        .await
        .expect("a service value bound to b")
        .observe_readiness(ObserveReadinessRequest {
            id: gated.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: gated.revision,
            observed_at,
        })
        .await
        .expect("the readiness observation");
    assert_eq!(
        store.observations.load(Ordering::SeqCst),
        1,
        "the observation reached the store's own override"
    );

    // No event of this store names a writer: neither the ones the service
    // builds nor the ones the store builds.
    let events = events_of(&call(&surface, None, "workgraph_events", json!({})).await);
    let told_all = || events.iter().map(told).collect::<Vec<_>>();
    let of_kind = |kind: &str| {
        events
            .iter()
            .filter(|event| event["kind"] == json!(kind))
            .collect::<Vec<_>>()
    };
    assert!(
        events.iter().all(|event| event.get("actor").is_none()),
        "no event of this store names a writer: {:?}",
        told_all()
    );
    for kind in ["claimed", "readiness_observed"] {
        let built = of_kind(kind);
        assert_eq!(built.len(), 1, "one {kind} event: {:?}", told_all());
        assert!(
            built[0].get("actor").is_none(),
            "the {kind} event this store built names no actor: {}",
            built[0]
        );
    }
    let ending = events
        .iter()
        .rev()
        .find(|event| event["item_id"].as_str() == Some(parent_id.as_str()))
        .unwrap_or_else(|| panic!("the parent has events: {:?}", told_all()));
    assert_eq!(ending["kind"], json!("closed"), "{ending}");
    assert!(
        ending.get("actor").is_none(),
        "the parent's end this store built names no actor: {ending}"
    );

    // Leaving out the caller's own events needs every event to name its
    // writer: on this store the request is refused, not answered unfiltered.
    let refused = try_call(
        &surface,
        Some(SESSION_A),
        "workgraph_events",
        json!({ "exclude_own": true }),
    )
    .await;
    let refusal = refused.expect_err("exclude_own is refused on a store that names no actor");
    assert!(
        refusal.contains("does not support this operation"),
        "the refusal is the store's typed one: {refusal}"
    );
    let typed = service
        .for_caller(member("a"))
        .await
        .expect("a service value bound to a")
        .events_page_in_feed(
            WorkGraphEventFilter::default(),
            &WorkGraphFeedFilter::default().excluding_own(true),
        )
        .await;
    assert!(
        matches!(typed, Err(WorkGraphError::UnsupportedBackend(_))),
        "the service's refusal is the unsupported-operation error: {typed:?}"
    );
    let plain = try_call(&surface, Some(SESSION_A), "workgraph_events", json!({})).await;
    assert!(
        plain.is_ok(),
        "the same read without exclude_own is answered: {plain:?}"
    );
}

/// Who a service value writes for is one fact, held by the store it writes
/// through: its caller is the caller of that store view. So a service built
/// on the store a bound copy hands out is bound to the same caller and
/// writes for it, and a service built on the unbound service's store is
/// bound to nobody and writes for nobody.
#[tokio::test]
async fn who_a_service_writes_for_is_the_caller_of_the_store_it_writes_through() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        assert!(scene.service.caller().is_none(), "sqlite={sqlite}");
        let bound = scene
            .service
            .for_caller(member("a"))
            .await
            .expect("a service value bound to a");
        assert_eq!(bound.caller(), Some(&member("a")), "sqlite={sqlite}");

        let on_bound = WorkGraphService::new(bound.store().clone());
        assert_eq!(
            on_bound.caller(),
            Some(&member("a")),
            "sqlite={sqlite}: a service built on a bound copy's store says whom it writes for"
        );
        let on_unbound = WorkGraphService::new(scene.service.store().clone());
        assert!(on_unbound.caller().is_none(), "sqlite={sqlite}");

        let create = |title: &str| CreateWorkItemRequest {
            title: title.to_string(),
            ..Default::default()
        };
        let by_a = on_bound
            .create(create("through the bound copy's store"))
            .await
            .expect("a create through the bound copy's store");
        let by_nobody = on_unbound
            .create(create("through the unbound service's store"))
            .await
            .expect("a create through the unbound service's store");

        let records = scene
            .service
            .events_page_in_feed(
                WorkGraphEventFilter::default(),
                &WorkGraphFeedFilter::default(),
            )
            .await
            .expect("the feed page")
            .events;
        let writer_of = |id: &WorkItemId| {
            records
                .iter()
                .find(|record| record.event.item_id.as_ref() == Some(id))
                .unwrap_or_else(|| panic!("sqlite={sqlite}: an event of {id:?}"))
                .actor
                .clone()
        };
        assert_eq!(
            writer_of(&by_a.id),
            on_bound.caller().cloned(),
            "sqlite={sqlite}: the event names the caller the service says it writes for"
        );
        assert_eq!(
            writer_of(&by_nobody.id),
            None,
            "sqlite={sqlite}: the unbound service's event is nobody's own"
        );
    }
}

/// What a store records beside an event does not change the event: on both
/// bundled stores the released event read serves exactly the events the
/// feed's records hold, and the JSON of a recorded event reads as the event
/// for a reader that knows the event alone, and as the record again.
#[tokio::test]
async fn the_released_event_read_serves_the_events_of_the_records() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let records = scene
            .service
            .events_page_in_feed(
                WorkGraphEventFilter::default(),
                &WorkGraphFeedFilter::default(),
            )
            .await
            .expect("the feed page")
            .events;
        let events = scene
            .service
            .events_page(WorkGraphEventFilter::default())
            .await
            .expect("the event page")
            .events;
        assert!(
            records.iter().any(|record| record.actor.is_some())
                && records
                    .iter()
                    .any(|record| record.previous_labels.is_some()),
            "sqlite={sqlite}: the scene holds events with a writer and with earlier labels"
        );
        assert_eq!(
            records
                .iter()
                .map(|record| record.event.clone())
                .collect::<Vec<_>>(),
            events,
            "sqlite={sqlite}: the released read serves the records' events"
        );
        for record in &records {
            let stored = serde_json::to_value(record).expect("record json");
            let event: WorkGraphEvent =
                serde_json::from_value(stored.clone()).expect("the event alone");
            assert_eq!(event, record.event, "sqlite={sqlite}: {stored}");
            let again: WorkGraphEventRecord =
                serde_json::from_value(stored.clone()).expect("the record again");
            assert_eq!(&again, record, "sqlite={sqlite}: {stored}");
        }
    }
}

/// The event is the struct the last release published: code that builds one
/// with a literal of its eight members, and takes one apart with a pattern
/// that names all eight and no rest, compiles as it stands. Who wrote an
/// event and the labels before it are not members of it.
#[test]
fn the_event_is_built_and_matched_by_its_eight_released_members() {
    let at = Utc::now();
    let event = WorkGraphEvent {
        seq: Some(7),
        realm_id: "realm".to_string(),
        namespace: WorkNamespace::default_namespace(),
        item_id: None,
        kind: crate::types::WorkGraphEventKind::Linked,
        at,
        payload: json!({ "edge": "a-b" }),
        facts: Vec::new(),
    };
    let WorkGraphEvent {
        seq,
        realm_id,
        namespace,
        item_id,
        kind,
        at: written_at,
        payload,
        facts,
    } = event;
    assert_eq!(seq, Some(7));
    assert_eq!(realm_id, "realm");
    assert_eq!(namespace, WorkNamespace::default_namespace());
    assert!(item_id.is_none());
    assert_eq!(kind, crate::types::WorkGraphEventKind::Linked);
    assert_eq!(written_at, at);
    assert_eq!(payload, json!({ "edge": "a-b" }));
    assert!(facts.is_empty());
}

/// A store written against the last release keeps no waits and no place for
/// a host's timer. The status read of the service lists nothing over it,
/// and a read of one wait by its id is refused as something the store
/// cannot do; it is not answered as a wait that does not exist. The tool
/// `workgraph_wait_status` is not offered there, and a raw call that names
/// it is answered `capability_unavailable`.
#[tokio::test]
async fn the_wait_status_read_over_a_store_that_keeps_no_waits() {
    let store = Arc::new(ReleasedStyleStore::new());
    let service = WorkGraphService::new(store.clone());

    let listed = service
        .wait_status(crate::WorkWaitStatusRequest::default())
        .await
        .expect("the list is answered");
    assert!(listed.waits.is_empty() && !listed.truncated, "{listed:?}");

    let by_id = crate::WorkWaitStatusRequest {
        wait_id: Some(crate::WorkWaitId::new("wait-of-no-store").expect("wait id")),
        ..Default::default()
    };
    let refusal = service
        .wait_status(by_id)
        .await
        .expect_err("a read by id is refused");
    assert!(
        matches!(refusal, WorkGraphError::UnsupportedBackend(_)),
        "{refusal:?}"
    );

    assert!(
        !crate::offered_workgraph_tools_list(&service)
            .iter()
            .any(|tool| tool["name"] == "workgraph_wait_status"),
        "the read is not offered over a store that keeps no waits"
    );
    let raw = crate::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_wait_status",
        &json!({ "waiter": { "kind": "session", "session_id": SESSION_A } }),
    )
    .await
    .expect_err("a raw call is refused");
    assert_eq!(
        raw.code,
        crate::WorkGraphToolErrorCode::CapabilityUnavailable,
        "{}",
        raw.message
    );
}
