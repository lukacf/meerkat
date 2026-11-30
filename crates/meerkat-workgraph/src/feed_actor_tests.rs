//! The actor of a WorkGraph event and the two feed filters of
//! `workgraph_events`, through the tool surface as an agent's call reaches
//! it: with the runtime identity of its session in the dispatch context and
//! the host's session resolver on the service.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, SessionId, ToolDispatchContext};
use serde_json::{Value, json};

use crate::types::{ObserveReadinessRequest, WorkOwnerKey};
use crate::{
    AttentionTargetRealmResolver, CreateWorkItemRequest, MemoryWorkGraphStore,
    SqliteWorkGraphStore, WorkGraphError, WorkGraphService, WorkGraphStore, WorkGraphToolSurface,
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

fn item_id(result: &Value) -> String {
    result["item"]["id"].as_str().expect("item id").to_string()
}

fn revision(result: &Value) -> u64 {
    result["item"]["revision"].as_u64().expect("item revision")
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

/// `labels` keeps the events of items that carried every named label when
/// the event was written: an item relabelled later keeps its earlier events
/// in the old label's feed and its later ones in the new one's, and an event
/// with no item is in no label's feed.
#[tokio::test]
async fn the_label_feed_reads_the_labels_an_item_carried_at_the_event() {
    for sqlite in [false, true] {
        let scene = scene(sqlite).await;
        let feed = |label: &'static str| {
            let surface = &scene.surface;
            async move {
                events_of(
                    &call(
                        surface,
                        Some(SESSION_B),
                        "workgraph_events",
                        json!({ "labels": [label] }),
                    )
                    .await,
                )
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
            feed("x").await,
            vec![
                item_event(&scene.a_item, "created"),
                item_event(&scene.a_item, "updated"),
                item_event(&scene.host_item, "created"),
            ],
            "sqlite={sqlite}: the x feed holds the events written while their item carried x"
        );
        assert_eq!(
            feed("y").await,
            vec![
                item_event(&scene.b_item, "created"),
                item_event(&scene.a_item, "updated"),
            ],
            "sqlite={sqlite}: the y feed holds b's item and a's item from its relabelling on"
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
            claimed["item"]["owner"]["key"], owner,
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
            ended["item"]["status"],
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
