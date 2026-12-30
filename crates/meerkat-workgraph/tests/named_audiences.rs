//! Named audiences through the surface a member's tools call: two readers of
//! one namespace, one inside a named audience and one outside it.
//!
//! The host's own service value creates the items (it reads every audience
//! and the host authorized it to set this one). Each reader is a copy of
//! that service with the grant the host gave that reader, and reads through
//! the tool entry a member's WorkGraph tools dispatch to.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use meerkat_workgraph::{
    AddEvidenceRequest, AttentionListRequest, CreateWorkItemRequest, LinkWorkItemsRequest,
    MemoryWorkGraphStore, UpdateWorkItemRequest, WorkAttentionBinding, WorkAudience, WorkEdge,
    WorkEdgeKind, WorkEvidenceRef, WorkGraphAudienceGrant, WorkGraphAudienceMembership,
    WorkGraphError, WorkGraphEvent, WorkGraphEventFilter, WorkGraphService, WorkGraphStore,
    WorkGraphStoreKind, WorkGraphToolError, WorkItem, WorkItemFilter, WorkItemId, WorkNamespace,
    WorkOwnerKey, handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};

const REALM: &str = "mob.ops";
const CONFIDENTIAL_TITLE: &str = "the acquisition's price";
const CHILD_TITLE: &str = "the acquisition's price, checked against the model";
const PUBLIC_TITLE: &str = "the quarter's plan";
const CONFIDENTIAL_EVIDENCE: &str = "evidence-of-the-price";
const CHILD_EVIDENCE: &str = "evidence-of-the-check";

/// What the row made, and its three service values.
struct Scene {
    host: WorkGraphService,
    inside: WorkGraphService,
    outside: WorkGraphService,
    public: WorkItem,
    confidential: WorkItem,
    child: WorkItem,
}

fn audience() -> WorkAudience {
    WorkAudience::new("finance").expect("an audience name")
}

fn request(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..CreateWorkItemRequest::default()
    }
}

fn evidence(id: &str) -> WorkEvidenceRef {
    serde_json::from_value(json!({
        "kind": "note",
        "id": id,
        "summary": format!("what {id} shows"),
    }))
    .expect("an evidence ref")
}

/// One namespace with a public item, an item confidential to "finance", a
/// child of that item with no audience of its own, and evidence on both.
async fn scene() -> Scene {
    scene_in(an_opted_in_memory_store().await).await
}

/// A memory store that its host opted into named audiences: the scenes of
/// this file write items with an audience, which a built-in store takes
/// only from that opt-in.
async fn an_opted_in_memory_store() -> Arc<dyn WorkGraphStore> {
    let store = MemoryWorkGraphStore::new();
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    Arc::new(store)
}

/// A row over the shared scene, once over the memory store and once over
/// the SQLite store: the two judge a reader differently (the first under
/// one guard, the second by key in one observation), and a row that holds
/// on one says nothing of the other.
macro_rules! on_both_stores {
    ($memory:ident, $sqlite:ident, $rows:ident) => {
        #[tokio::test]
        async fn $memory() {
            $rows(scene().await).await;
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[tokio::test]
        async fn $sqlite() {
            let dir = tempfile::tempdir().expect("a directory for the store");
            let store = an_opted_in_sqlite_store(&dir).await;
            $rows(scene_in(Arc::new(store)).await).await;
        }
    };
}

/// A SQLite store in `dir` that its host opted into named audiences: the
/// scenes of this file write items with an audience, which the SQLite
/// store takes only from that opt-in.
#[cfg(not(target_arch = "wasm32"))]
async fn an_opted_in_sqlite_store(
    dir: &tempfile::TempDir,
) -> meerkat_workgraph::SqliteWorkGraphStore {
    let store = meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
        .expect("the store");
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    store
}

/// [`scene`] over the store given.
async fn scene_in(store: Arc<dyn WorkGraphStore>) -> Scene {
    let host = WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("the public item");
    let confidential = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the confidential item");
    assert_eq!(
        confidential.audience().expect("its audience"),
        Some(audience())
    );
    let child = host.create(request(CHILD_TITLE)).await.expect("the child");
    assert_eq!(child.audience().expect("its audience"), None);
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: child.id.clone(),
        to_id: confidential.id.clone(),
    })
    .await
    .expect("the child's parent edge");
    let confidential = host
        .add_evidence(AddEvidenceRequest {
            id: confidential.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: confidential.revision,
            evidence: evidence(CONFIDENTIAL_EVIDENCE),
        })
        .await
        .expect("evidence on the confidential item");
    let child = host
        .add_evidence(AddEvidenceRequest {
            id: child.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: child.revision,
            evidence: evidence(CHILD_EVIDENCE),
        })
        .await
        .expect("evidence on the child");
    Scene {
        inside: host
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::member_of([audience()])),
        outside: host
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience()),
        host,
        public,
        confidential,
        child,
    }
}

async fn call(service: &WorkGraphService, tool: &str, arguments: Value) -> Value {
    handle_unscoped_workgraph_tools_call(service, tool, &arguments)
        .await
        .unwrap_or_else(|error| panic!("{tool} was refused: {error:?}"))
}

async fn refused(service: &WorkGraphService, tool: &str, arguments: Value) -> WorkGraphToolError {
    match handle_unscoped_workgraph_tools_call(service, tool, &arguments).await {
        Ok(answer) => panic!("{tool} answered: {answer}"),
        Err(error) => error,
    }
}

/// Everything of the confidential subtree that an answer could carry: the
/// two ids, the two titles and the two evidence ids.
fn confidential_marks(scene: &Scene) -> Vec<String> {
    vec![
        scene.confidential.id.as_str().to_string(),
        scene.child.id.as_str().to_string(),
        CONFIDENTIAL_TITLE.to_string(),
        CONFIDENTIAL_EVIDENCE.to_string(),
        CHILD_EVIDENCE.to_string(),
    ]
}

fn ids_of(items: &Value) -> Vec<String> {
    let mut ids = items
        .as_array()
        .expect("an items array")
        .iter()
        .map(|item| item["id"].as_str().expect("an item id").to_string())
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// A READER OUTSIDE A NAMED AUDIENCE IS GIVEN NOTHING OF ITS ITEMS. The item
/// that is confidential to "finance", its child (which has no audience of
/// its own and reads its parent's), their evidence and their events reach
/// the reader the host put inside the audience, on list, get, events and
/// snapshot. The reader outside is given none of them on any of the four:
/// no row, no event, no snapshot entry, no edge to them; its totals count
/// only what it is given; and its get of each is the answer of an id that
/// names nothing.
async fn a_reader_outside_a_named_audience_is_given_nothing_of_its_items_rows(scene: Scene) {
    let all = sorted(vec![
        scene.public.id.as_str().to_string(),
        scene.confidential.id.as_str().to_string(),
        scene.child.id.as_str().to_string(),
    ]);
    let marks = confidential_marks(&scene);

    // Inside the audience: everything, on the four reads.
    let list = call(&scene.inside, "workgraph_list", json!({})).await;
    assert_eq!(ids_of(&list["items"]), all, "{list}");
    assert_eq!(list["total_items"], 3, "{list}");
    let got = call(
        &scene.inside,
        "workgraph_get",
        json!({ "id": scene.confidential.id }),
    )
    .await;
    assert!(got.to_string().contains(CONFIDENTIAL_EVIDENCE), "{got}");
    let got = call(
        &scene.inside,
        "workgraph_get",
        json!({ "id": scene.child.id }),
    )
    .await;
    assert!(got.to_string().contains(CHILD_EVIDENCE), "{got}");
    let events = call(&scene.inside, "workgraph_events", json!({})).await;
    for mark in &marks {
        assert!(events.to_string().contains(mark), "{mark}: {events}");
    }
    let snapshot = call(&scene.inside, "workgraph_snapshot", json!({})).await;
    assert_eq!(ids_of(&snapshot["snapshot"]["items"]), all, "{snapshot}");
    assert_eq!(
        snapshot["snapshot"]["edges"]
            .as_array()
            .expect("the edges")
            .len(),
        1,
        "{snapshot}"
    );

    // Outside the audience: the public item and nothing else.
    let only_public = vec![scene.public.id.as_str().to_string()];
    let list = call(&scene.outside, "workgraph_list", json!({})).await;
    assert_eq!(ids_of(&list["items"]), only_public, "{list}");
    assert_eq!(
        list["total_items"], 1,
        "the total counts only the rows the reader is given: {list}"
    );
    let events = call(&scene.outside, "workgraph_events", json!({})).await;
    for mark in &marks {
        assert!(
            !events.to_string().contains(mark),
            "an event of the confidential subtree reached the reader ({mark}): {events}"
        );
    }
    assert!(events.to_string().contains(PUBLIC_TITLE), "{events}");
    let snapshot = call(&scene.outside, "workgraph_snapshot", json!({})).await;
    assert_eq!(
        ids_of(&snapshot["snapshot"]["items"]),
        only_public,
        "{snapshot}"
    );
    for mark in &marks {
        assert!(
            !snapshot.to_string().contains(mark),
            "the snapshot carries {mark}: {snapshot}"
        );
    }
    assert_eq!(snapshot["snapshot"]["total_items"], 1, "{snapshot}");

    // A get of each is the answer of an id that names nothing.
    let absent = refused(
        &scene.outside,
        "workgraph_get",
        json!({ "id": "item_that_names_nothing" }),
    )
    .await;
    for hidden in [&scene.confidential, &scene.child] {
        let error = refused(&scene.outside, "workgraph_get", json!({ "id": hidden.id })).await;
        assert_eq!(
            format!("{error:?}").replace(hidden.id.as_str(), "item_that_names_nothing"),
            format!("{absent:?}"),
            "a confidential item is told apart from absence"
        );
    }
}

/// The error a tool call answers, with `id` spelled as the made-up id, so
/// that the answer for an item the caller is not given can be compared
/// with the answer for an id that names nothing.
fn spelled_absent(error: &WorkGraphToolError, id: &str) -> String {
    format!("{error:?}").replace(id, ABSENT)
}

const ABSENT: &str = "item_that_names_nothing";

/// A MUTATION OF AN ITEM THE CALLER IS NOT GIVEN IS THE ANSWER OF AN ID THAT
/// NAMES NOTHING, AND WRITES NOTHING. The reader outside the audience
/// names the confidential item, and its child, to every tool that writes an
/// item or an edge: update, block, claim, close, add evidence, and a link
/// with it at either end. Each answer is the answer the same call gets for
/// a made-up id, and neither item moved.
async fn a_mutation_of_an_item_the_caller_is_not_given_is_the_answer_of_an_absent_id_rows(
    scene: Scene,
) {
    let calls = |id: &str| {
        vec![
            (
                "workgraph_update",
                json!({ "id": id, "expected_revision": 1, "title": "renamed from outside" }),
            ),
            (
                "workgraph_block",
                json!({ "id": id, "expected_revision": 1 }),
            ),
            (
                "workgraph_unblock",
                json!({ "id": id, "expected_revision": 1 }),
            ),
            (
                "workgraph_claim",
                json!({
                    "id": id,
                    "expected_revision": 1,
                    "owner": { "key": { "kind": "agent", "id": "somebody-outside" } },
                }),
            ),
            (
                "workgraph_close",
                json!({ "id": id, "expected_revision": 1, "status": "cancelled" }),
            ),
            (
                "workgraph_add_evidence",
                json!({
                    "id": id,
                    "expected_revision": 1,
                    "evidence": { "kind": "note", "id": "evidence-from-outside" },
                }),
            ),
            (
                "workgraph_link",
                json!({ "kind": "related", "from_id": id, "to_id": scene.public.id }),
            ),
            (
                "workgraph_link",
                json!({ "kind": "related", "from_id": scene.public.id, "to_id": id }),
            ),
        ]
    };
    for hidden in [&scene.confidential, &scene.child] {
        let named = calls(hidden.id.as_str());
        let absent = calls(ABSENT);
        for ((tool, arguments), (_, absent_arguments)) in named.into_iter().zip(absent) {
            let error = refused(&scene.outside, tool, arguments).await;
            let absent = refused(&scene.outside, tool, absent_arguments).await;
            // The made-up id is refused for being absent, not for the shape
            // of the call: an item call names the id it did not find, and a
            // link is the machine's refusal of an edge to a missing end.
            let about_the_id = if tool == "workgraph_link" {
                "ValidateLink"
            } else {
                ABSENT
            };
            assert!(
                format!("{absent:?}").contains(about_the_id),
                "{tool} refuses a made-up id for being absent: {absent:?}"
            );
            assert_eq!(
                spelled_absent(&error, hidden.id.as_str()),
                format!("{absent:?}"),
                "{tool} tells an item the caller is not given apart from absence"
            );
        }
        let now = scene
            .host
            .get(None, None, hidden.id.clone())
            .await
            .expect("the host reads the item");
        assert_eq!(
            (now.revision, now.title.as_str(), now.evidence_refs.len()),
            (hidden.revision, hidden.title.as_str(), 1),
            "a refused mutation wrote nothing"
        );
    }
    let edges = call(&scene.inside, "workgraph_snapshot", json!({})).await;
    assert_eq!(
        edges["snapshot"]["edges"]
            .as_array()
            .expect("the edges")
            .len(),
        1,
        "no edge was written: {edges}"
    );
}

/// AN AUDIENCE IS SET ONLY BY A WRITER ITS HOST AUTHORIZED. Belonging to
/// an audience authorizes nothing: the reader inside "finance" can neither
/// create an item in it, nor put an item into it, nor take one out of it.
/// What that caller reads is `InvalidInput` with one sentence that names
/// the audience it named and nothing of any item. The host's own service
/// value, which its host authorized to set "finance", puts the public item
/// into the audience (the reader outside is then given nothing of it) and
/// takes it out again (it is given it again). A writer authorized for
/// another audience cannot take an item out of this one. The act binds the
/// revision the writer read.
async fn an_audience_is_set_only_by_a_writer_its_host_authorized_rows(scene: Scene) {
    let not_authorized = "this caller is not authorized by its host to set the audience 'finance'";
    let refused_assignment = |result: Result<WorkItem, WorkGraphError>| match result {
        Err(WorkGraphError::InvalidInput(message)) => assert_eq!(message, not_authorized),
        other => panic!("expected the assignment refused, got {other:?}"),
    };

    refused_assignment(
        scene
            .inside
            .create_with_audience(request("made by a member of the audience"), audience())
            .await,
    );
    refused_assignment(
        scene
            .inside
            .set_audience(
                None,
                None,
                scene.public.id.clone(),
                scene.public.revision,
                Some(audience()),
            )
            .await,
    );
    refused_assignment(
        scene
            .inside
            .set_audience(
                None,
                None,
                scene.confidential.id.clone(),
                scene.confidential.revision,
                None,
            )
            .await,
    );
    let legal = WorkAudience::new("legal").expect("an audience name");
    refused_assignment(
        scene
            .host
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([legal]))
            .set_audience(
                None,
                None,
                scene.confidential.id.clone(),
                scene.confidential.revision,
                None,
            )
            .await,
    );
    let list = call(&scene.host, "workgraph_list", json!({})).await;
    assert_eq!(list["total_items"], 3, "nothing was created: {list}");

    // The revision the writer read binds the act.
    let stale = scene
        .host
        .set_audience(
            None,
            None,
            scene.public.id.clone(),
            scene.public.revision + 7,
            Some(audience()),
        )
        .await;
    assert!(
        matches!(stale, Err(WorkGraphError::StaleRevision { .. })),
        "{stale:?}"
    );

    // Into the audience: the reader outside is given nothing of the item.
    let confidential_now = scene
        .host
        .set_audience(
            None,
            None,
            scene.public.id.clone(),
            scene.public.revision,
            Some(audience()),
        )
        .await
        .expect("the host's authorized writer sets the audience");
    assert_eq!(
        confidential_now.audience().expect("its audience"),
        Some(audience())
    );
    assert_eq!(confidential_now.revision, scene.public.revision + 1);
    let list = call(&scene.outside, "workgraph_list", json!({})).await;
    assert_eq!(list["total_items"], 0, "{list}");
    let events = call(&scene.outside, "workgraph_events", json!({})).await;
    assert!(
        !events.to_string().contains(PUBLIC_TITLE),
        "an event written before the item was confidential still reaches the reader: {events}"
    );
    refused(
        &scene.outside,
        "workgraph_get",
        json!({ "id": scene.public.id }),
    )
    .await;

    // Out of it again: the reader is given the item again.
    let public_again = scene
        .host
        .set_audience(
            None,
            None,
            scene.public.id.clone(),
            confidential_now.revision,
            None,
        )
        .await
        .expect("the host's authorized writer clears the audience");
    assert_eq!(public_again.audience().expect("its audience"), None);
    let list = call(&scene.outside, "workgraph_list", json!({})).await;
    assert_eq!(
        ids_of(&list["items"]),
        vec![scene.public.id.as_str().to_string()]
    );
}

fn seqs_of(events: &Value) -> Vec<i64> {
    events["events"]
        .as_array()
        .expect("the events")
        .iter()
        .map(|event| event["seq"].as_i64().expect("a sequence"))
        .collect()
}

/// A READER'S MARK, PAGES AND CURSOR ARE OF WHAT IT IS GIVEN. The reader
/// outside the audience walks the events one at a time: every page holds
/// an event it is given, `truncated` says whether another such event
/// follows, and the walk ends having passed nothing of the confidential
/// subtree. A write to the confidential item moves the mark of the reader
/// inside and not the mark, nor the list's anchor, of the reader outside; a
/// write to the public item moves both.
///
/// What the sequences do tell: an event's sequence is its place in the one
/// ledger of the store, so the sequences a reader is given have gaps. A
/// gap says that the store wrote something the reader is not given; it does
/// not say what, for whom, or in which realm or namespace: a write in
/// another realm of the same store leaves the same gap.
async fn a_readers_mark_pages_and_cursor_are_of_what_it_is_given_rows(scene: Scene) {
    let marks = confidential_marks(&scene);
    scene
        .host
        .create(request("a second public item"))
        .await
        .expect("a public item written after the confidential subtree");

    // The walk, one event at a time.
    let all = call(&scene.outside, "workgraph_events", json!({})).await;
    let given = seqs_of(&all);
    assert_eq!(given.len(), 2, "the two public items' events: {all}");
    assert!(
        given[1] - given[0] > 1,
        "the confidential subtree's events lie between them: {given:?}"
    );
    let mut walked = Vec::new();
    let mut after_seq = None::<i64>;
    loop {
        let arguments = match after_seq {
            Some(after_seq) => json!({ "limit": 1, "after_seq": after_seq }),
            None => json!({ "limit": 1 }),
        };
        let page = call(&scene.outside, "workgraph_events", arguments).await;
        for mark in &marks {
            assert!(!page.to_string().contains(mark), "{mark}: {page}");
        }
        let seqs = seqs_of(&page);
        assert_eq!(
            seqs.len(),
            1,
            "a page holds an event the reader is given: {page}"
        );
        walked.extend(seqs);
        if page["truncated"] == true {
            after_seq = Some(page["next_after_seq"].as_i64().expect("the next position"));
        } else {
            break;
        }
    }
    assert_eq!(walked, given, "the walk passes exactly the reader's events");

    // The marks before.
    let mark_of = |events: &Value| events["event_high_water_mark"].clone();
    let outside_mark = mark_of(&all);
    let inside_mark = mark_of(&call(&scene.inside, "workgraph_events", json!({})).await);
    let outside_anchor =
        call(&scene.outside, "workgraph_list", json!({})).await["anchor_event_seq"].clone();
    let outside_snapshot_mark = call(&scene.outside, "workgraph_snapshot", json!({})).await
        ["snapshot"]["event_high_water_mark"]
        .clone();
    assert_eq!(outside_mark, json!(given.last().copied()));
    assert_eq!(outside_snapshot_mark, outside_mark);

    // A write to the confidential item moves only the mark of the reader
    // who is given it.
    call(
        &scene.host,
        "workgraph_update",
        json!({
            "id": scene.confidential.id,
            "expected_revision": scene.confidential.revision,
            "title": "the acquisition's price, revised",
        }),
    )
    .await;
    let events = call(&scene.outside, "workgraph_events", json!({})).await;
    assert_eq!(mark_of(&events), outside_mark, "{events}");
    assert_eq!(seqs_of(&events), given);
    let list = call(&scene.outside, "workgraph_list", json!({})).await;
    assert_eq!(list["anchor_event_seq"], outside_anchor, "{list}");
    assert_eq!(list["changed_since_anchor"], false, "{list}");
    let snapshot = call(&scene.outside, "workgraph_snapshot", json!({})).await;
    assert_eq!(
        snapshot["snapshot"]["event_high_water_mark"], outside_snapshot_mark,
        "{snapshot}"
    );
    let inside_after = mark_of(&call(&scene.inside, "workgraph_events", json!({})).await);
    assert_ne!(inside_after, inside_mark);

    // A write in another realm of the same store, then one to the public
    // item: the reader's mark moves for the second, and its sequences show
    // a gap for the first exactly as for the confidential write.
    let elsewhere = WorkGraphService::with_scope(
        scene.host.store().clone(),
        "mob.elsewhere",
        WorkNamespace::default(),
    );
    elsewhere
        .create(request("another realm's work"))
        .await
        .expect("a write in another realm");
    call(
        &scene.host,
        "workgraph_update",
        json!({
            "id": scene.public.id,
            "expected_revision": scene.public.revision,
            "title": "the quarter's plan, revised",
        }),
    )
    .await;
    let events = call(&scene.outside, "workgraph_events", json!({})).await;
    let now = seqs_of(&events);
    assert_eq!(now.len(), given.len() + 1, "{events}");
    assert_eq!(mark_of(&events), json!(now.last().copied()));
    let last = *now.last().expect("the public write's event");
    let before = *given.last().expect("the reader's earlier events");
    assert!(
        last - before >= 3,
        "between the reader's last two events the store wrote a confidential event and another \
         realm's, and the reader's sequences show one gap for both: {now:?}"
    );
    for mark in &marks {
        assert!(!events.to_string().contains(mark), "{mark}: {events}");
    }
    assert!(
        !events.to_string().contains("another realm's work"),
        "{events}"
    );
}

/// A CHILD READS ITS PARENTS', AND AN AUDIENCE OF ITS OWN DECIDES. Under
/// the item that is confidential to "finance": a grandchild with no
/// audience reads through two parents up; a child with the audience
/// "legal" is given to the reader in "legal", who is not given its parent
/// nor the edge to it, and not to the reader in "finance"; an item with no
/// audience and two parents, one of them confidential, is given only where
/// both parents are. A service value with no grant is outside every
/// audience, and the host's own reads everything.
async fn a_child_reads_its_parents_and_an_audience_of_its_own_decides_rows(scene: Scene) {
    let legal = WorkAudience::new("legal").expect("an audience name");
    let host = scene
        .host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), legal.clone()]));
    let parent_of = |child: &WorkItem, parent: &WorkItem| LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: child.id.clone(),
        to_id: parent.id.clone(),
    };
    let grandchild = host.create(request("a grandchild")).await.expect("create");
    host.link(parent_of(&grandchild, &scene.child))
        .await
        .expect("link");
    let own = host
        .create_with_audience(
            request("a child with an audience of its own"),
            legal.clone(),
        )
        .await
        .expect("create");
    host.link(parent_of(&own, &scene.confidential))
        .await
        .expect("link");
    let two_parents = host
        .create(request("a child of a public and a confidential item"))
        .await
        .expect("create");
    host.link(parent_of(&two_parents, &scene.public))
        .await
        .expect("link");
    host.link(parent_of(&two_parents, &scene.confidential))
        .await
        .expect("link");

    let given_to = |service: WorkGraphService| async move {
        let snapshot = call(&service, "workgraph_snapshot", json!({})).await;
        let listed = call(&service, "workgraph_list", json!({})).await;
        assert_eq!(
            ids_of(&snapshot["snapshot"]["items"]),
            ids_of(&listed["items"]),
            "the list and the snapshot give one reader the same items"
        );
        (
            ids_of(&listed["items"]),
            snapshot["snapshot"]["edges"]
                .as_array()
                .expect("the edges")
                .len(),
        )
    };
    let id = |item: &WorkItem| item.id.as_str().to_string();

    let (finance_reads, finance_edges) = given_to(scene.inside.clone()).await;
    assert_eq!(
        finance_reads,
        sorted(vec![
            id(&scene.public),
            id(&scene.confidential),
            id(&scene.child),
            id(&grandchild),
            id(&two_parents),
        ])
    );
    assert_eq!(
        finance_edges, 4,
        "every edge but the one to the child in \"legal\""
    );

    let (legal_reads, legal_edges) = given_to(
        host.clone()
            .with_audience_grant(WorkGraphAudienceGrant::member_of([legal])),
    )
    .await;
    assert_eq!(legal_reads, sorted(vec![id(&scene.public), id(&own)]));
    assert_eq!(legal_edges, 0, "no edge to an item the reader is not given");

    let (outside_reads, outside_edges) = given_to(scene.outside.clone()).await;
    assert_eq!(outside_reads, vec![id(&scene.public)]);
    assert_eq!(outside_edges, 0);

    let (ungranted_reads, _) = given_to(WorkGraphService::with_scope(
        host.store().clone(),
        REALM,
        WorkNamespace::default(),
    ))
    .await;
    assert_eq!(
        ungranted_reads,
        vec![id(&scene.public)],
        "a service value with no grant is outside every audience"
    );

    let (host_reads, host_edges) = given_to(host.clone()).await;
    assert_eq!(host_reads.len(), 6);
    assert_eq!(host_edges, 5);
}

/// The host's answer for the row's callers: one member is in "finance",
/// one caller the host cannot answer for, and everybody else is in no
/// audience.
struct Membership;

const MEMBER_IN_FINANCE: &str = "ops/analyst";
const CALLER_THE_HOST_CANNOT_ANSWER_FOR: &str = "ops/unknown";
/// The caller the host binds for its own reads of everything.
const THE_HOSTS_OWN_CALLER: &str = "ops/host";

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for Membership {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        match caller.id.as_str() {
            MEMBER_IN_FINANCE => Ok(WorkGraphAudienceGrant::member_of([audience()])),
            THE_HOSTS_OWN_CALLER => Ok(WorkGraphAudienceGrant::host()),
            CALLER_THE_HOST_CANNOT_ANSWER_FOR => Err(WorkGraphError::Store(
                "the host's membership source is not readable".to_string(),
            )),
            _ => Ok(WorkGraphAudienceGrant::outside_every_audience()),
        }
    }
}

fn member(id: &str) -> WorkOwnerKey {
    serde_json::from_value(json!({ "kind": "agent", "id": id })).expect("an owner key")
}

/// A BOUND CALLER READS AS ITS HOST SAYS, AND AS NOTHING ELSE. The host
/// installs its membership source on its service and binds a copy to each
/// caller. The member the host put in "finance" is given the confidential
/// subtree; another member is given the public item only; a caller the
/// source cannot answer for is given what has no audience (the row below
/// says what else it is told). A copy bound from a value with a grant set
/// by hand does not keep that reach: the bound caller belongs to no
/// audience.
async fn a_bound_caller_reads_as_its_host_says_and_as_nothing_else_rows(scene: Scene) {
    let host = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(Membership));
    let listed = |service: WorkGraphService| async move {
        ids_of(&call(&service, "workgraph_list", json!({})).await["items"])
    };

    let analyst = host
        .for_caller(member(MEMBER_IN_FINANCE))
        .await
        .expect("a copy bound to the member in the audience");
    assert_eq!(analyst.caller(), Some(&member(MEMBER_IN_FINANCE)));
    assert_eq!(listed(analyst).await.len(), 3);

    let other = host
        .for_caller(member("ops/somebody-else"))
        .await
        .expect("a copy bound to another member");
    assert_eq!(
        listed(other).await,
        vec![scene.public.id.as_str().to_string()]
    );

    // A caller the source cannot answer for is bound all the same: its
    // membership is not known, so it is given what has no audience.
    let unknown = host
        .for_caller(member(CALLER_THE_HOST_CANNOT_ANSWER_FOR))
        .await
        .expect("a copy bound to a caller whose membership could not be read");
    assert!(unknown.audience_membership_unreadable());
    assert_eq!(
        listed(unknown).await,
        vec![scene.public.id.as_str().to_string()]
    );

    // The host's own value reads every audience; a caller bound from it
    // with no membership source installed does not.
    assert_eq!(listed(scene.host.clone()).await.len(), 3);
    let unsourced = scene
        .host
        .for_caller(member(MEMBER_IN_FINANCE))
        .await
        .expect("a copy bound with no membership source");
    assert_eq!(
        listed(unsourced).await,
        vec![scene.public.id.as_str().to_string()],
        "a bound caller never keeps the reach of the value it was bound from"
    );
}

/// How many writes the row puts on the confidential item above the reader's
/// newest event: more than a store reads of its ledger at a time.
const CONFIDENTIAL_WRITES_ABOVE_THE_READER: usize = 300;

fn mark_of(answer: &Value) -> Value {
    answer["event_high_water_mark"].clone()
}

async fn retitled(host: &WorkGraphService, item: &WorkItem, title: String) -> WorkItem {
    host.update(
        serde_json::from_value::<UpdateWorkItemRequest>(json!({
            "id": item.id,
            "expected_revision": item.revision,
            "title": title,
        }))
        .expect("an update request"),
    )
    .await
    .expect("the write")
}

/// A READER'S MARK IS ITS NEWEST EVENT, HOWEVER MUCH OF THE LEDGER ABOVE IT
/// THE READER IS NOT GIVEN. The confidential item is written first: the
/// reader outside is given nothing and its mark is absent. One public item
/// follows, and then more writes to the confidential item than a store reads
/// of its ledger at a time: the outside reader's mark, its list anchor and
/// its events stay at the public item's one event, and a read after that
/// event is given nothing and keeps the mark. The reader inside follows the
/// top of the ledger. One public write moves the outside reader's mark to
/// the top; a confidential write after it does not move it again.
async fn a_readers_mark_is_its_newest_event(store: Arc<dyn WorkGraphStore>) {
    let host = WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let inside = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::member_of([audience()]));
    let outside = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());

    let mut confidential = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the confidential item");
    let nothing = call(&outside, "workgraph_events", json!({})).await;
    assert_eq!(seqs_of(&nothing), Vec::<i64>::new(), "{nothing}");
    assert_eq!(mark_of(&nothing), Value::Null, "{nothing}");

    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("the public item");
    let one = call(&outside, "workgraph_events", json!({})).await;
    let given = seqs_of(&one);
    assert_eq!(given.len(), 1, "the public item's event: {one}");
    let public_mark = json!(given[0]);
    assert_eq!(mark_of(&one), public_mark, "{one}");

    for n in 0..CONFIDENTIAL_WRITES_ABOVE_THE_READER {
        confidential = retitled(
            &host,
            &confidential,
            format!("{CONFIDENTIAL_TITLE}, revision {n}"),
        )
        .await;
    }
    let events = call(&outside, "workgraph_events", json!({})).await;
    assert_eq!(mark_of(&events), public_mark, "{events}");
    assert_eq!(seqs_of(&events), given, "{events}");
    assert_eq!(events["truncated"], false, "{events}");
    assert!(!events.to_string().contains(CONFIDENTIAL_TITLE), "{events}");
    let after = call(
        &outside,
        "workgraph_events",
        json!({ "after_seq": given[0] }),
    )
    .await;
    assert_eq!(seqs_of(&after), Vec::<i64>::new(), "{after}");
    assert_eq!(mark_of(&after), public_mark, "{after}");
    let list = call(&outside, "workgraph_list", json!({})).await;
    assert_eq!(list["anchor_event_seq"], public_mark, "{list}");
    assert_eq!(ids_of(&list["items"]), vec![public.id.as_str().to_string()]);

    let top = mark_of(&call(&host, "workgraph_events", json!({ "limit": 1 })).await);
    let inside_mark = mark_of(&call(&inside, "workgraph_events", json!({ "limit": 1 })).await);
    assert_eq!(inside_mark, top, "the reader inside follows the ledger");
    assert!(
        top.as_i64().expect("the top of the ledger") - given[0]
            >= i64::try_from(CONFIDENTIAL_WRITES_ABOVE_THE_READER).expect("a count"),
        "every confidential write lies above the outside reader's mark: {top} over {public_mark}"
    );

    retitled(&host, &public, "the quarter's plan, revised".to_string()).await;
    let moved = call(&outside, "workgraph_events", json!({})).await;
    let top = mark_of(&call(&host, "workgraph_events", json!({ "limit": 1 })).await);
    assert_eq!(mark_of(&moved), top, "{moved}");
    assert_eq!(seqs_of(&moved).len(), 2, "{moved}");

    retitled(
        &host,
        &confidential,
        format!("{CONFIDENTIAL_TITLE}, once more"),
    )
    .await;
    let kept = call(&outside, "workgraph_events", json!({})).await;
    assert_eq!(mark_of(&kept), top, "{kept}");
    assert_eq!(seqs_of(&kept), seqs_of(&moved), "{kept}");
}

#[tokio::test]
async fn a_readers_mark_is_its_newest_event_in_the_memory_store() {
    a_readers_mark_is_its_newest_event(an_opted_in_memory_store().await).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_readers_mark_is_its_newest_event_in_the_sqlite_store() {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = an_opted_in_sqlite_store(&dir).await;
    a_readers_mark_is_its_newest_event(Arc::new(store)).await;
}

/// Everything a caller with no identity can read of the namespace through
/// the tool entry: the list, the ready set, the snapshot, the events and
/// one item by id, each answer as the bytes the entry returns. One member
/// is left out: the snapshot's `captured_at`, which is the time of the read
/// itself and differs between any two reads.
async fn every_read(surface: &WorkGraphService, id: &str) -> Vec<(&'static str, String)> {
    let mut answers = Vec::new();
    for (tool, arguments) in [
        ("workgraph_list", json!({})),
        ("workgraph_ready", json!({})),
        ("workgraph_snapshot", json!({})),
        ("workgraph_events", json!({})),
        ("workgraph_get", json!({ "id": id })),
    ] {
        let mut answer = call(surface, tool, arguments).await;
        if tool == "workgraph_snapshot" {
            let removed = answer["snapshot"]
                .as_object_mut()
                .expect("the snapshot")
                .remove("captured_at");
            assert!(removed.is_some(), "the snapshot states when it was read");
        }
        answers.push((tool, answer.to_string()));
    }
    answers
}

/// A READ MADE WITH NO CALLER IS GIVEN NOTHING OF AN AUDIENCE ONCE A
/// MEMBERSHIP SOURCE IS INSTALLED. The value a tool surface holds has the
/// host's source and is bound to no caller: it belongs to no audience,
/// whatever reach the value it was made from had. One store, read twice by
/// that value through the tool entry: before any item with an audience
/// exists, and after the host made an item confidential to "finance", a
/// child under it, evidence on it and a write to it. Every answer (list,
/// ready, snapshot, events, a get) is byte for byte the same, so nothing in
/// them says that such an item exists; a get of the confidential id answers
/// as an id that names nothing. The scene does differ: the member the
/// source puts in "finance" is given the subtree, and so is the caller the
/// host binds as its own.
#[tokio::test]
async fn a_read_with_no_caller_is_given_nothing_of_an_audience_once_a_source_is_installed() {
    let store = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let surface = host.clone().with_audience_membership(Arc::new(Membership));
    assert!(surface.audience_membership_installed());
    assert_eq!(surface.caller(), None);

    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("the public item");
    host.create(request("a second public item"))
        .await
        .expect("a second public item");
    let before = every_read(&surface, public.id.as_str()).await;

    let confidential = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the confidential item");
    let child = host.create(request(CHILD_TITLE)).await.expect("the child");
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: child.id.clone(),
        to_id: confidential.id.clone(),
    })
    .await
    .expect("the child's parent edge");
    let confidential = host
        .add_evidence(AddEvidenceRequest {
            id: confidential.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: confidential.revision,
            evidence: evidence(CONFIDENTIAL_EVIDENCE),
        })
        .await
        .expect("evidence on the confidential item");
    retitled(
        &host,
        &confidential,
        format!("{CONFIDENTIAL_TITLE}, revised"),
    )
    .await;

    let after = every_read(&surface, public.id.as_str()).await;
    for ((tool, was), (_, is)) in before.iter().zip(&after) {
        assert!(
            was == is,
            "{tool} answers differently once an audience's item exists:\n{was}\n{is}"
        );
    }
    let hidden = refused(&surface, "workgraph_get", json!({ "id": confidential.id })).await;
    let absent = refused(&surface, "workgraph_get", json!({ "id": ABSENT })).await;
    assert_eq!(
        spelled_absent(&hidden, confidential.id.as_str()),
        format!("{absent:?}")
    );

    // The scene does differ for a caller the host answers for.
    let listed = |service: WorkGraphService| async move {
        ids_of(&call(&service, "workgraph_list", json!({})).await["items"]).len()
    };
    let analyst = surface
        .for_caller(member(MEMBER_IN_FINANCE))
        .await
        .expect("the member in the audience");
    assert_eq!(listed(analyst).await, 4);
    let own = surface
        .for_caller(member(THE_HOSTS_OWN_CALLER))
        .await
        .expect("the caller the host binds as its own");
    assert_eq!(listed(own).await, 4);
    assert_eq!(listed(surface.clone()).await, 2);
}

/// A PARENT EDGE UNDER AN AUDIENCE IS MADE ONLY BY A WRITER ITS HOST
/// AUTHORIZED. A child with no audience of its own reads its parents', so
/// putting a public item under a confidential one takes it from every
/// reader outside the audience. The member of the audience is given both
/// items and may set no audience: its link is refused with the sentence a
/// refused assignment has, by the tool and by the service, and the public
/// item is still given to the reader outside. The host's value, which may
/// set the audience, makes the link, and then the item is the audience's.
/// A link that is no parent edge, and a parent edge under an item every
/// reader is given, assign nothing and are taken from the member.
async fn a_parent_edge_under_an_audience_is_made_only_by_a_writer_its_host_authorized_rows(
    scene: Scene,
) {
    let not_authorized = "this caller is not authorized by its host to set the audience 'finance'";
    let under = |parent: &WorkItem| LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: scene.public.id.clone(),
        to_id: parent.id.clone(),
    };

    match scene.inside.link(under(&scene.confidential)).await {
        Err(WorkGraphError::InvalidInput(message)) => assert_eq!(message, not_authorized),
        other => panic!("expected the parent edge refused, got {other:?}"),
    }
    let by_tool = refused(
        &scene.inside,
        "workgraph_link",
        json!({ "kind": "parent", "from_id": scene.public.id, "to_id": scene.child.id }),
    )
    .await;
    assert!(
        format!("{by_tool:?}").contains(not_authorized),
        "a parent that reads the audience through its own parent assigns it too: {by_tool:?}"
    );
    let outside = ids_of(&call(&scene.outside, "workgraph_list", json!({})).await["items"]);
    assert_eq!(outside, vec![scene.public.id.as_str().to_string()]);

    // What assigns nothing is the member's to do.
    let second = scene
        .host
        .create(request("a second public item"))
        .await
        .expect("a second public item");
    scene
        .inside
        .link(LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Related,
            from_id: scene.public.id.clone(),
            to_id: scene.confidential.id.clone(),
        })
        .await
        .expect("an edge that is no parent edge");
    scene
        .inside
        .link(under(&second))
        .await
        .expect("a parent edge under an item every reader is given");
    let outside = sorted(ids_of(
        &call(&scene.outside, "workgraph_list", json!({})).await["items"],
    ));
    assert_eq!(
        outside,
        sorted(vec![
            scene.public.id.as_str().to_string(),
            second.id.as_str().to_string()
        ])
    );

    // The host's value may set the audience, and so may put an item under it.
    scene
        .host
        .link(LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: WorkEdgeKind::Parent,
            from_id: second.id.clone(),
            to_id: scene.confidential.id.clone(),
        })
        .await
        .expect("the host's parent edge");
    let outside = ids_of(&call(&scene.outside, "workgraph_list", json!({})).await["items"]);
    assert!(
        outside.is_empty(),
        "both public items now read the audience through a parent: {outside:?}"
    );
}

fn admission_key(key: &str) -> meerkat_workgraph::WorkAdmissionKey {
    serde_json::from_value(json!(key)).expect("an admission key")
}

/// A KEYED CREATE ANSWERS NOTHING OF AN ITEM THE CALLER IS NOT GIVEN. The
/// reader outside the audience made an item under a key; the host then made
/// that item confidential. The same keyed create by that reader would
/// replay the item as it stands, and one with other content would name its
/// id: now the create is refused as a key that is already used, with
/// neither the item nor its id, and the observation of the key answers what
/// it answers for a key nobody used. The reader inside the audience still
/// gets the replay and the conflict as before.
async fn a_keyed_create_answers_nothing_of_an_item_the_caller_is_not_given_rows(scene: Scene) {
    let key = || admission_key("the-quarterly-item");
    let made = match scene
        .outside
        .create_idempotent(key(), request("made under a key"))
        .await
        .expect("the keyed create")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Created(item) => item,
        other => panic!("expected a created item, got {other:?}"),
    };
    scene
        .host
        .set_audience(None, None, made.id.clone(), made.revision, Some(audience()))
        .await
        .expect("the host makes the item confidential");

    for title in ["made under a key", "another request under the same key"] {
        let answer = scene.outside.create_idempotent(key(), request(title)).await;
        match &answer {
            Err(WorkGraphError::Conflict(message)) => {
                assert!(
                    !message.contains(made.id.as_str()),
                    "the refusal names the item: {message}"
                );
            }
            other => panic!("expected the key refused as used, got {other:?}"),
        }
        let observed = scene
            .outside
            .observe_admission(key(), request(title))
            .await
            .expect("the observation");
        assert!(
            observed.is_none(),
            "the observation answers for an item the caller is not given: {observed:?}"
        );
    }
    let unused = scene
        .outside
        .observe_admission(admission_key("a-key-nobody-used"), request("x"))
        .await
        .expect("the observation of an unused key");
    assert!(unused.is_none());

    // The reader inside the audience is answered as before.
    match scene
        .inside
        .create_idempotent(key(), request("made under a key"))
        .await
        .expect("the replay")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Replayed(item) => assert_eq!(item.id, made.id),
        other => panic!("expected the replay, got {other:?}"),
    }
    match scene
        .inside
        .create_idempotent(key(), request("another request under the same key"))
        .await
        .expect("the conflict")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Conflict {
            existing_item_id, ..
        } => assert_eq!(existing_item_id, made.id),
        other => panic!("expected the conflict, got {other:?}"),
    }
}

/// AN ATTENTION PROJECTION NAMES NO PARENT THE READER IS NOT GIVEN. A goal
/// confidential to "legal" stands under the item confidential to "finance",
/// and its attention binding asks for the parents' context. The reader in
/// "legal" is given the goal and its binding and neither the parent nor the
/// edge to it: its projection holds no parent ref, no parent state, and no
/// word of the parent's title, id or description. The reader in both
/// audiences gets the parent in all three.
#[tokio::test]
async fn an_attention_projection_names_no_parent_the_reader_is_not_given() {
    let legal = WorkAudience::new("legal").expect("an audience name");
    let store = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), legal.clone()]));
    let parent = host
        .create_with_audience(
            CreateWorkItemRequest {
                title: CONFIDENTIAL_TITLE.to_string(),
                description: Some("the price is four hundred million".to_string()),
                ..CreateWorkItemRequest::default()
            },
            audience(),
        )
        .await
        .expect("the parent in finance");
    let goal = host
        .create_goal(
            serde_json::from_value(json!({
                "title": "review the contract",
                "target": {
                    "kind": "session",
                    "session_id": "019e63c2-0000-7000-8000-0000000000a9",
                },
                "mode": "review",
                "completion_policy": { "kind": "self_attest" },
                "delegated_authority": "add_evidence",
                "projection_policy": { "max_text_chars": 4096, "include_parent_context": true },
            }))
            .expect("a goal request"),
        )
        .await
        .expect("the goal");
    let item = host
        .set_audience(
            None,
            None,
            goal.item.id.clone(),
            goal.item.revision,
            Some(legal.clone()),
        )
        .await
        .expect("the goal in legal");
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: item.id.clone(),
        to_id: parent.id.clone(),
    })
    .await
    .expect("the goal under the parent");

    let projection_for = |grant: WorkGraphAudienceGrant| {
        let reader = host.clone().with_audience_grant(grant);
        let binding_id = goal.attention.binding_id.clone();
        async move {
            reader
                .attention_projection(
                    serde_json::from_value(json!({ "binding_id": binding_id }))
                        .expect("a projection request"),
                )
                .await
                .expect("the projection")
                .projection
        }
    };

    let in_legal = projection_for(WorkGraphAudienceGrant::member_of([legal.clone()])).await;
    assert!(
        in_legal.parent_refs.is_empty(),
        "{:?}",
        in_legal.parent_refs
    );
    assert!(
        in_legal.parent_context.is_empty(),
        "{:?}",
        in_legal.parent_context
    );
    let whole = serde_json::to_string(&in_legal).expect("the projection as it is answered");
    for word in [
        parent.id.as_str(),
        CONFIDENTIAL_TITLE,
        "four hundred million",
    ] {
        assert!(!whole.contains(word), "{word}: {whole}");
    }

    let in_both = projection_for(WorkGraphAudienceGrant::member_of([audience(), legal])).await;
    assert_eq!(in_both.parent_refs.len(), 1);
    assert_eq!(in_both.parent_context.len(), 1);
    assert!(in_both.text.rendered.contains(CONFIDENTIAL_TITLE));
}

/// THE SAME SCENE OVER THE SQLITE STORE: there the reader is judged by key,
/// the item's row and its parent edges. The child has no audience of its
/// own and is the audience's only through its parent edge: the reader
/// outside is given neither it nor the confidential item on the list, by
/// id, in the snapshot or in the events, and the reader inside is given
/// both.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_child_reads_its_parents_by_key_in_the_sqlite_store() {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = an_opted_in_sqlite_store(&dir).await;
    let scene = scene_in(Arc::new(store)).await;
    let marks = confidential_marks(&scene);

    let listed = ids_of(&call(&scene.outside, "workgraph_list", json!({})).await["items"]);
    assert_eq!(listed, vec![scene.public.id.as_str().to_string()]);
    for hidden in [&scene.confidential, &scene.child] {
        let by_id = refused(&scene.outside, "workgraph_get", json!({ "id": hidden.id })).await;
        let absent = refused(&scene.outside, "workgraph_get", json!({ "id": ABSENT })).await;
        assert_eq!(
            spelled_absent(&by_id, hidden.id.as_str()),
            format!("{absent:?}")
        );
    }
    for tool in ["workgraph_snapshot", "workgraph_events", "workgraph_ready"] {
        let answer = call(&scene.outside, tool, json!({})).await.to_string();
        for mark in &marks {
            assert!(!answer.contains(mark), "{tool} holds {mark}: {answer}");
        }
    }

    let inside = sorted(ids_of(
        &call(&scene.inside, "workgraph_list", json!({})).await["items"],
    ));
    assert_eq!(inside.len(), 3);
    let child = call(
        &scene.inside,
        "workgraph_get",
        json!({ "id": scene.child.id }),
    )
    .await;
    assert!(child.to_string().contains(CHILD_TITLE), "{child}");
    let events = call(&scene.inside, "workgraph_events", json!({})).await;
    assert!(events.to_string().contains(CHILD_EVIDENCE), "{events}");
}

/// A CALLER WHOSE MEMBERSHIP COULD NOT BE READ IS GIVEN WHAT HAS NO
/// AUDIENCE, AND IS TOLD. The host's source fails for one caller. That
/// caller is not refused: every item without an audience is served to it,
/// every item with one is withheld, and a get of a withheld item answers
/// as an id that names nothing. Each answer made for it carries the member
/// `audience_membership: "unreadable"`, so a member knows its view may be
/// incomplete; the member is there in a store that holds nothing
/// confidential too, so it tells of the outage and of nothing else. A
/// write that needs the caller's membership (setting an audience) is
/// refused as the source not being available; a write of an item without
/// an audience is taken. A caller the source answers for gets no such
/// member.
#[tokio::test]
async fn a_caller_whose_membership_could_not_be_read_is_given_what_has_no_audience_and_is_told() {
    let marker = json!("unreadable");
    for with_a_confidential_item in [true, false] {
        let store = an_opted_in_memory_store().await;
        let host = WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
        let public = host
            .create(request(PUBLIC_TITLE))
            .await
            .expect("the public item");
        let confidential = if with_a_confidential_item {
            Some(
                host.create_with_audience(request(CONFIDENTIAL_TITLE), audience())
                    .await
                    .expect("the confidential item"),
            )
        } else {
            None
        };
        let surface = host.clone().with_audience_membership(Arc::new(Membership));
        let unknown = surface
            .for_caller(member(CALLER_THE_HOST_CANNOT_ANSWER_FOR))
            .await
            .expect("a caller whose membership could not be read is still bound");
        assert!(unknown.audience_membership_unreadable());

        for (tool, arguments) in [
            ("workgraph_list", json!({})),
            ("workgraph_ready", json!({})),
            ("workgraph_snapshot", json!({})),
            ("workgraph_events", json!({})),
            ("workgraph_get", json!({ "id": public.id })),
        ] {
            let answer = call(&unknown, tool, arguments).await;
            assert_eq!(
                answer["audience_membership"], marker,
                "{tool} does not say that the caller's membership could not be read: {answer}"
            );
            assert!(
                !answer.to_string().contains(CONFIDENTIAL_TITLE),
                "{tool}: {answer}"
            );
        }
        let listed = ids_of(&call(&unknown, "workgraph_list", json!({})).await["items"]);
        assert_eq!(listed, vec![public.id.as_str().to_string()]);
        if let Some(confidential) = &confidential {
            let hidden = refused(&unknown, "workgraph_get", json!({ "id": confidential.id })).await;
            let absent = refused(&unknown, "workgraph_get", json!({ "id": ABSENT })).await;
            assert_eq!(
                spelled_absent(&hidden, confidential.id.as_str()),
                format!("{absent:?}")
            );
        }

        // A refusal says the same of its caller. The typed member is on
        // every refusal made for it (an unknown id, a malformed argument,
        // an unknown tool), and beside it the error is the one a caller
        // whose membership the host knows is answered: the two are told
        // apart by the member, never by the text.
        let known = surface
            .for_caller(member(MEMBER_IN_FINANCE))
            .await
            .expect("a caller the source answers for");
        let refusal_of = async |service: &WorkGraphService, tool: &str, arguments: &Value| {
            meerkat_workgraph::answer_unscoped_workgraph_tools_call(service, tool, arguments)
                .await
                .expect_err("the call answered")
        };
        for (tool, arguments) in [
            ("workgraph_get", json!({ "id": ABSENT })),
            ("workgraph_get", json!({ "id": 7 })),
            ("workgraph_no_such_tool", json!({})),
        ] {
            let told = refusal_of(&unknown, tool, &arguments).await;
            assert_eq!(
                told.audience_membership,
                Some(meerkat_workgraph::WorkAudienceMembershipMarker::Unreadable),
                "{tool} {arguments} is refused without a word of the caller's membership: {told:?}"
            );
            let plain = refusal_of(&known, tool, &arguments).await;
            assert_eq!(plain.audience_membership, None, "{tool}: {plain:?}");
            assert_eq!(told.error, plain.error, "{tool} {arguments}");
            // What the model reads is rendered from the typed refusal.
            assert!(
                told.to_string().starts_with(&plain.to_string())
                    && told.to_string() != plain.to_string(),
                "{told} / {plain}"
            );
        }
        if let Some(confidential) = &confidential {
            let hidden =
                refusal_of(&unknown, "workgraph_get", &json!({ "id": confidential.id })).await;
            assert_eq!(
                hidden.audience_membership,
                Some(meerkat_workgraph::WorkAudienceMembershipMarker::Unreadable),
                "{hidden:?}"
            );
        }

        // A write of an item without an audience is taken, and says the same.
        let written = call(
            &unknown,
            "workgraph_update",
            json!({
                "id": public.id,
                "expected_revision": public.revision,
                "title": "the quarter's plan, revised",
            }),
        )
        .await;
        assert_eq!(written["audience_membership"], marker, "{written}");
        // A write that needs the membership is refused as the source not
        // being available.
        match unknown
            .create_with_audience(request("made by the unknown caller"), audience())
            .await
        {
            Err(WorkGraphError::BackingStoreUnavailable { backend, .. }) => {
                assert_eq!(backend, "audience membership");
            }
            other => panic!("expected the source reported as not available, got {other:?}"),
        }

        // A caller the source answers for is told nothing of the kind.
        let analyst = surface
            .for_caller(member(MEMBER_IN_FINANCE))
            .await
            .expect("the member in the audience");
        assert!(!analyst.audience_membership_unreadable());
        let answer = call(&analyst, "workgraph_list", json!({})).await;
        assert!(answer.get("audience_membership").is_none(), "{answer}");
    }
}

/// A host's own store: an implementor outside this crate that holds its rows
/// in another store and forwards the trait's required methods to it. It
/// says nothing about audiences, so it keeps the trait's answer: an audience
/// written to it is not safe from a build that does not know audiences.
struct OwnStore {
    rows: Arc<dyn WorkGraphStore>,
}

#[async_trait::async_trait]
impl WorkGraphStore for OwnStore {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Custom
    }

    // The wrapped store is told what the host states of the attention
    // ledger: a store that wraps another forwards it.
    fn attention_ledger_host_stated(
        &self,
        statement: &meerkat_workgraph::AttentionLedgerHostStart,
    ) {
        self.rows.attention_ledger_host_stated(statement);
    }

    async fn get_store_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.rows.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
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
        self.rows.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.rows.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: chrono::DateTime<chrono::Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.rows.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.rows.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.rows.list_events(filter).await
    }
}

/// The items and the events of the row's namespace as the store under the
/// host's own store holds them, in a form two reads can be compared in.
async fn held_by(rows: &Arc<dyn WorkGraphStore>) -> (Value, Value) {
    let items = rows
        .list_items(WorkItemFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(WorkNamespace::default()),
            include_terminal: true,
            ..WorkItemFilter::default()
        })
        .await
        .expect("the store's items");
    let events = rows
        .list_events(WorkGraphEventFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(WorkNamespace::default()),
            ..WorkGraphEventFilter::default()
        })
        .await
        .expect("the store's events");
    (
        serde_json::to_value(items).expect("the items as a value"),
        serde_json::to_value(events).expect("the events as a value"),
    )
}

fn assert_refused_by_the_kind_of_store(refused: &WorkGraphError) {
    assert!(
        matches!(refused, WorkGraphError::UnsupportedBackend(kind) if kind == "custom"),
        "{refused:?}"
    );
}

/// AN ITEM WITH AN AUDIENCE IS WRITTEN ONLY TO A STORE A BUILD THAT DOES NOT
/// KNOW AUDIENCES CANNOT TAKE IT FROM. Such a build reads an item without
/// its audience and writes it back without it, and the item is then given to
/// every reader. A store that does not say it is safe from that
/// (`WorkGraphStore::keeps_audiences`, false unless the implementor says
/// otherwise) takes no item with an audience from the service: creating one
/// and setting one are refused as an unsupported backend, with nothing
/// written. An item with no audience is taken as before. The store the
/// host's own store holds its rows in takes both, asked itself.
async fn an_item_with_an_audience_is_written_only_to_a_store_that_keeps_audiences_rows(
    rows: Arc<dyn WorkGraphStore>,
) {
    assert!(rows.keeps_audiences());
    let own: Arc<dyn WorkGraphStore> = Arc::new(OwnStore {
        rows: Arc::clone(&rows),
    });
    assert!(!own.keeps_audiences());
    let grant = || WorkGraphAudienceGrant::host().assigning([audience()]);
    let host = WorkGraphService::with_scope(own, REALM, WorkNamespace::default())
        .with_audience_grant(grant());

    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("an item with no audience is taken as before");
    let before = held_by(&rows).await;

    let refused = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect_err("an item with an audience on a store that does not keep audiences");
    assert_refused_by_the_kind_of_store(&refused);
    let refused = host
        .set_audience(
            None,
            None,
            public.id.clone(),
            public.revision,
            Some(audience()),
        )
        .await
        .expect_err("an audience set on a store that does not keep audiences");
    assert_refused_by_the_kind_of_store(&refused);
    assert_eq!(
        held_by(&rows).await,
        before,
        "a refused audience write left a row or an event"
    );

    // A writer the host did not authorize is told that, and nothing of the
    // store.
    let unauthorized = host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host())
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect_err("a writer the host did not authorize");
    assert!(
        matches!(unauthorized, WorkGraphError::InvalidInput(_)),
        "{unauthorized:?}"
    );

    let direct = WorkGraphService::with_scope(rows, REALM, WorkNamespace::default())
        .with_audience_grant(grant());
    let confidential = direct
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the store itself takes an item with an audience");
    assert_eq!(
        confidential.audience().expect("its audience"),
        Some(audience())
    );
    let set = direct
        .set_audience(
            None,
            None,
            public.id.clone(),
            public.revision,
            Some(audience()),
        )
        .await
        .expect("the store itself takes an audience set on an item");
    assert_eq!(set.audience().expect("its audience"), Some(audience()));
}

/// A host's own store over rows it holds in this process, in a memory store
/// its host opted in.
#[tokio::test]
async fn a_hosts_own_store_takes_no_item_with_an_audience() {
    an_item_with_an_audience_is_written_only_to_a_store_that_keeps_audiences_rows(
        an_opted_in_memory_store().await,
    )
    .await;
}

/// A MEMORY STORE TAKES AN AUDIENCE ONLY FROM ITS HOST'S OPT-IN, AS THE
/// SQLITE STORE DOES. A host that said nothing of audiences has a memory
/// store that keeps none: the service refuses to create an item with an
/// audience and to set one, as an unsupported backend, and the store's own
/// writers refuse an item with an audience handed to them, with nothing
/// written. The store says that its realm and namespace never held an
/// audience, so nothing is hidden there from any reader. From the opt-in
/// the same store takes both writes, and a view of the store for a caller
/// shares the opt-in.
#[tokio::test]
async fn a_memory_store_takes_an_audience_only_from_its_hosts_opt_in() {
    let memory = MemoryWorkGraphStore::new();
    let rows: Arc<dyn WorkGraphStore> = Arc::new(memory);
    assert!(
        !rows.keeps_audiences(),
        "a memory store keeps audiences before its host's opt-in"
    );
    let grant = || WorkGraphAudienceGrant::host().assigning([audience()]);
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(grant());
    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("an item with no audience is taken as before");
    let before = held_by(&rows).await;

    let refused = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect_err("an item with an audience before the opt-in");
    assert!(
        matches!(&refused, WorkGraphError::UnsupportedBackend(kind) if kind == "memory"),
        "{refused:?}"
    );
    let refused = host
        .set_audience(
            None,
            None,
            public.id.clone(),
            public.revision,
            Some(audience()),
        )
        .await
        .expect_err("an audience set before the opt-in");
    assert!(
        matches!(&refused, WorkGraphError::UnsupportedBackend(kind) if kind == "memory"),
        "{refused:?}"
    );

    // The store's own writers, handed an item that has an audience: an
    // item made by an opted-in store's host, written to this one.
    let elsewhere = an_opted_in_memory_store().await;
    let made =
        WorkGraphService::with_scope(Arc::clone(&elsewhere), REALM, WorkNamespace::default())
            .with_audience_grant(grant())
            .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
            .await
            .expect("an item with an audience, made elsewhere");
    let its_event = elsewhere
        .list_events(WorkGraphEventFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(WorkNamespace::default()),
            ..WorkGraphEventFilter::default()
        })
        .await
        .expect("the events of the other store")
        .pop()
        .expect("the event of its creation");
    let refused = rows
        .insert_item(made, its_event)
        .await
        .expect_err("the store's writer, handed an item with an audience before the opt-in");
    assert!(
        matches!(&refused, WorkGraphError::UnsupportedBackend(kind) if kind == "memory"),
        "{refused:?}"
    );
    assert_eq!(
        held_by(&rows).await,
        before,
        "a refused audience write left a row or an event"
    );
    assert_eq!(
        rows.audience_history(REALM, &WorkNamespace::default())
            .await
            .expect("the store's history"),
        meerkat_workgraph::WorkGraphAudienceHistory::NeverHeld,
        "a store that takes no audience has held none"
    );

    // The host's opt-in, taken through a caller's view of the store.
    rows.attributed()
        .expect("the memory store names its writers")
        .for_actor(member(MEMBER_IN_FINANCE))
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    assert!(rows.keeps_audiences(), "the opt-in is the store's");
    let confidential = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("an item with an audience after the opt-in");
    assert_eq!(
        confidential.audience().expect("its audience"),
        Some(audience())
    );
    let set = host
        .set_audience(
            None,
            None,
            public.id.clone(),
            public.revision,
            Some(audience()),
        )
        .await
        .expect("an audience set after the opt-in");
    assert_eq!(set.audience().expect("its audience"), Some(audience()));
}

/// A store that wraps the SQLite store and does not forward the answer is
/// refused as well: the wrapper is asked, not what it wraps.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_store_that_wraps_the_sqlite_store_and_does_not_forward_its_answer_takes_no_item_with_an_audience()
 {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = an_opted_in_sqlite_store(&dir).await;
    an_item_with_an_audience_is_written_only_to_a_store_that_keeps_audiences_rows(Arc::new(store))
        .await;
}

const SESSION_OUTSIDE: &str = "019e63c2-0000-7000-8000-0000000000d1";
const SESSION_INSIDE: &str = "019e63c2-0000-7000-8000-0000000000d2";
const SESSION_THE_HOST_CANNOT_ANSWER_FOR: &str = "019e63c2-0000-7000-8000-0000000000d3";

/// The host's membership source for the sessions of the feed row: one
/// session is in "finance", one the host cannot answer for, and every other
/// session is in no audience.
struct SessionMembership;

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for SessionMembership {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        match caller.id.as_str() {
            SESSION_INSIDE => Ok(WorkGraphAudienceGrant::member_of([audience()])),
            SESSION_THE_HOST_CANNOT_ANSWER_FOR => Err(WorkGraphError::Store(
                "the host's membership source is not readable".to_string(),
            )),
            _ => Ok(WorkGraphAudienceGrant::outside_every_audience()),
        }
    }
}

/// One tool call through the agent tool surface as the session `session`:
/// the surface binds the copy of its service for that session and answers
/// from it.
async fn dispatched(
    surface: &meerkat_workgraph::WorkGraphToolSurface,
    session: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, meerkat_core::error::ToolError> {
    dispatched_in(
        surface,
        &meerkat_core::ToolDispatchContext::default().with_runtime_identity(
            meerkat_core::SessionId::parse(session).expect("a session id"),
            None,
        ),
        tool,
        arguments,
    )
    .await
}

/// One tool call through the agent tool surface with no session: a dispatch
/// that carries no runtime identity acts for no caller.
async fn dispatched_with_no_session(
    surface: &meerkat_workgraph::WorkGraphToolSurface,
    tool: &str,
    arguments: Value,
) -> Result<Value, meerkat_core::error::ToolError> {
    dispatched_in(
        surface,
        &meerkat_core::ToolDispatchContext::default(),
        tool,
        arguments,
    )
    .await
}

async fn dispatched_in(
    surface: &meerkat_workgraph::WorkGraphToolSurface,
    context: &meerkat_core::ToolDispatchContext,
    tool: &str,
    arguments: Value,
) -> Result<Value, meerkat_core::error::ToolError> {
    use meerkat_core::AgentToolDispatcher;
    let raw = serde_json::value::RawValue::from_string(arguments.to_string()).expect("arguments");
    let outcome = surface
        .dispatch_with_context(
            meerkat_core::types::ToolCallView {
                id: "feed-call",
                name: tool,
                args: &raw,
            },
            context,
        )
        .await?;
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("the tool's answer"))
}

/// How many more events the row puts on the confidential item between the
/// reader's two reads, and between the reader's two events.
const MORE_CONFIDENTIAL_EVENTS: usize = 9;

/// THE EVENT FEED OF THE TOOL SURFACE GIVES A READER OUTSIDE AN AUDIENCE
/// NONE OF ITS ITEMS' EVENTS. The feed read answers each event as its store
/// recorded it; the reader is part of that read. A session outside the
/// audience, calling `workgraph_events` through the agent tool surface, is
/// given the public item's events and no other: nothing of the confidential
/// item is in any member of the answer, the page's cut and its mark are of
/// what the reader is given, and the answer is byte for byte the same when
/// the confidential item has one event and when it has ten. The session
/// inside the audience is given all of them. A session the host cannot
/// answer for is refused an item it is not given as an unknown id, and the
/// refusal, made from the copy bound for that call, says that its
/// membership could not be read.
///
/// THE RESIDUAL, stated as its own assertion at the end: an event's
/// sequence is its place in the one ledger of the store, so the sequences
/// of two events the reader IS given are apart by the places it was not
/// given. The page tells nothing else of them.
async fn the_event_feed_gives_a_reader_outside_an_audience_none_of_its_events(
    store: Arc<dyn WorkGraphStore>,
) {
    let host = WorkGraphService::with_scope(Arc::clone(&store), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let surface = meerkat_workgraph::WorkGraphToolSurface::new(
        WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
            .with_audience_membership(Arc::new(SessionMembership)),
    );
    let feed = |session: &'static str, arguments: Value| {
        let surface = &surface;
        async move {
            dispatched(surface, session, "workgraph_events", arguments)
                .await
                .expect("the events tool")
        }
    };

    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("the public item");
    let mut confidential = host
        .create_with_audience(
            CreateWorkItemRequest {
                labels: std::collections::BTreeSet::from(["price-sensitive".to_string()]),
                ..request(CONFIDENTIAL_TITLE)
            },
            audience(),
        )
        .await
        .expect("the confidential item");

    // One confidential event, then ten: the same answer, byte for byte, of
    // the whole feed and of the feed under the confidential item's label.
    let with_one = feed(SESSION_OUTSIDE, json!({})).await;
    let label_with_one = feed(SESSION_OUTSIDE, json!({ "labels": ["price-sensitive"] })).await;
    for n in 0..MORE_CONFIDENTIAL_EVENTS {
        confidential = retitled(
            &host,
            &confidential,
            format!("{CONFIDENTIAL_TITLE}, revision {n}"),
        )
        .await;
    }
    let with_ten = feed(SESSION_OUTSIDE, json!({})).await;
    assert_eq!(with_one.to_string(), with_ten.to_string());
    let label_with_ten = feed(SESSION_OUTSIDE, json!({ "labels": ["price-sensitive"] })).await;
    assert_eq!(label_with_one.to_string(), label_with_ten.to_string());
    // The label's feed holds nothing for this reader, and says no more
    // follows: only the confidential item carries the label.
    assert_eq!(
        seqs_of(&label_with_ten),
        Vec::<i64>::new(),
        "{label_with_ten}"
    );
    assert_eq!(
        label_with_ten["truncated"],
        json!(false),
        "{label_with_ten}"
    );
    assert_eq!(
        label_with_ten.get("next_after_seq"),
        None,
        "{label_with_ten}"
    );

    // None of the item's events, and nothing of the item in any member.
    let events = with_ten["events"].as_array().expect("the events");
    assert_eq!(events.len(), 1, "{with_ten}");
    assert_eq!(events[0]["item_id"], json!(public.id), "{with_ten}");
    let answer = with_ten.to_string();
    for told in [
        confidential.id.as_str(),
        CONFIDENTIAL_TITLE,
        "price-sensitive",
        "finance",
    ] {
        assert!(
            !answer.contains(told),
            "the answer holds {told:?}: {answer}"
        );
    }
    // Count, cut and mark are of what the reader is given.
    let own = seqs_of(&with_ten);
    assert_eq!(with_ten["truncated"], json!(false), "{with_ten}");
    assert_eq!(with_ten.get("next_after_seq"), None, "{with_ten}");
    assert_eq!(mark_of(&with_ten), json!(own[0]), "{with_ten}");

    // The reader inside is given every event: the row is not empty-handed.
    let inside = feed(SESSION_INSIDE, json!({})).await;
    assert_eq!(seqs_of(&inside).len(), 2 + MORE_CONFIDENTIAL_EVENTS);

    // The reader's next event: its page is cut and continued over its own
    // events alone.
    retitled(&host, &public, format!("{PUBLIC_TITLE}, revised")).await;
    let first = feed(SESSION_OUTSIDE, json!({ "limit": 1 })).await;
    assert_eq!(seqs_of(&first), vec![own[0]], "{first}");
    assert_eq!(first["truncated"], json!(true), "{first}");
    assert_eq!(first["next_after_seq"], json!(own[0]), "{first}");
    let second = feed(SESSION_OUTSIDE, json!({ "after_seq": own[0], "limit": 1 })).await;
    let later = seqs_of(&second);
    assert_eq!(later.len(), 1, "{second}");
    assert_eq!(second["truncated"], json!(false), "{second}");
    assert_eq!(mark_of(&second), json!(later[0]), "{second}");
    assert!(
        !second.to_string().contains(confidential.id.as_str()),
        "{second}"
    );

    // A session the host cannot answer for: the confidential item is an
    // unknown id to it, and the refusal says its membership was not read.
    let refused = dispatched(
        &surface,
        SESSION_THE_HOST_CANNOT_ANSWER_FOR,
        "workgraph_get",
        json!({ "id": confidential.id }),
    )
    .await
    .expect_err("an item the caller is not given");
    let meerkat_core::error::ToolError::ExecutionFailed { message } = refused else {
        panic!("the refusal is not an execution failure: {refused:?}");
    };
    assert!(
        message.ends_with(
            "; audience_membership: unreadable (your audience membership could not be read, so your view may be incomplete)"
        ),
        "{message}"
    );
    let unknown = dispatched(
        &surface,
        SESSION_OUTSIDE,
        "workgraph_get",
        json!({ "id": confidential.id }),
    )
    .await
    .expect_err("an item the caller is not given");
    let meerkat_core::error::ToolError::ExecutionFailed { message: plain } = unknown else {
        panic!("the refusal is not an execution failure: {unknown:?}");
    };
    assert!(message.starts_with(&plain), "{message} / {plain}");

    // THE RESIDUAL. The reader's two events are apart by the places of the
    // events it was not given: one confidential create and the writes after
    // it. This is what a sequence still tells; a feed that gives a reader
    // no place in the ledger turns exactly this assertion.
    let withheld = i64::try_from(1 + MORE_CONFIDENTIAL_EVENTS).expect("a count");
    assert_eq!(later[0] - own[0] - 1, withheld);

    // THE FILTERED READS keep or drop only among the events the reader is
    // given. A public item under the confidential item's label: the label's
    // feed is that item's event for the reader outside, and the
    // confidential item's events with it for the reader inside.
    let labelled = host
        .create(CreateWorkItemRequest {
            labels: std::collections::BTreeSet::from(["price-sensitive".to_string()]),
            ..request("a public item under the same label")
        })
        .await
        .expect("the public item under the label");
    let item_ids = |page: &Value| -> Vec<String> {
        page["events"]
            .as_array()
            .expect("the events")
            .iter()
            .map(|event| event["item_id"].as_str().expect("an item id").to_string())
            .collect()
    };
    let by_label = feed(SESSION_OUTSIDE, json!({ "labels": ["price-sensitive"] })).await;
    assert_eq!(
        item_ids(&by_label),
        vec![labelled.id.as_str().to_string()],
        "{by_label}"
    );
    assert_eq!(by_label["truncated"], json!(false), "{by_label}");
    assert_eq!(by_label.get("next_after_seq"), None, "{by_label}");
    let by_label_inside = feed(SESSION_INSIDE, json!({ "labels": ["price-sensitive"] })).await;
    assert_eq!(
        seqs_of(&by_label_inside).len(),
        2 + MORE_CONFIDENTIAL_EVENTS,
        "{by_label_inside}"
    );
    // The feed without the reader's own events: an event the reader wrote
    // is left out, and nothing of the confidential item comes in.
    let own_write = dispatched(
        &surface,
        SESSION_OUTSIDE,
        "workgraph_create",
        json!({ "title": "written by the reader outside" }),
    )
    .await
    .expect("the reader's own write");
    // An agent's write answers its receipt.
    let own_id = own_write["receipt"]["id"]
        .as_str()
        .expect("an item id")
        .to_string();
    let without_own = feed(SESSION_OUTSIDE, json!({ "exclude_own": true })).await;
    assert_eq!(
        item_ids(&without_own),
        vec![
            public.id.as_str().to_string(),
            public.id.as_str().to_string(),
            labelled.id.as_str().to_string(),
        ],
        "{without_own}"
    );
    assert_eq!(without_own["truncated"], json!(false), "{without_own}");
    let whole = feed(SESSION_OUTSIDE, json!({})).await;
    assert_eq!(item_ids(&whole).last(), Some(&own_id), "{whole}");
    for page in [&by_label, &without_own, &whole] {
        let answer = page.to_string();
        for told in [confidential.id.as_str(), CONFIDENTIAL_TITLE, "finance"] {
            assert!(
                !answer.contains(told),
                "the answer holds {told:?}: {answer}"
            );
        }
    }
}

#[tokio::test]
async fn the_event_feed_gives_a_reader_outside_an_audience_none_of_its_events_in_the_memory_store()
{
    the_event_feed_gives_a_reader_outside_an_audience_none_of_its_events(
        an_opted_in_memory_store().await,
    )
    .await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn the_event_feed_gives_a_reader_outside_an_audience_none_of_its_events_in_the_sqlite_store()
{
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = an_opted_in_sqlite_store(&dir).await;
    the_event_feed_gives_a_reader_outside_an_audience_none_of_its_events(Arc::new(store)).await;
}

/// A GRANT SET BY HAND ON A TOOL SURFACE'S VALUE IS THE STANDING OF A
/// DISPATCH WITH NO SESSION ONLY. A dispatch that carries a session is bound
/// to that session's caller, and a bound caller takes nothing of a grant set
/// by hand: the grant was the value's own. So behind a surface whose value
/// the host put inside "finance" by hand, a session is outside the audience
/// for its reads and for its writes alike: its get of the confidential item
/// and its update of it are each the answer the same call gets for an id
/// that names nothing, no list, ready, snapshot or feed read gives it
/// anything of the item, and the item did not move. The same reads
/// dispatched with no session are judged by the grant set by hand and are
/// given the item. A host that wants a session inside an audience through
/// its tools installs a membership source.
#[tokio::test]
async fn a_session_behind_a_surface_with_a_grant_set_by_hand_is_outside_for_reads_and_writes_alike()
{
    let store = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&store), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let public = host
        .create(request(PUBLIC_TITLE))
        .await
        .expect("the public item");
    let confidential = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the confidential item");
    let surface = meerkat_workgraph::WorkGraphToolSurface::new(
        WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
            .with_audience_grant(WorkGraphAudienceGrant::member_of([audience()])),
    );
    let both = sorted(vec![
        public.id.as_str().to_string(),
        confidential.id.as_str().to_string(),
    ]);

    // With no session the grant set by hand judges the read: the item is
    // given.
    let got =
        dispatched_with_no_session(&surface, "workgraph_get", json!({ "id": confidential.id }))
            .await
            .expect("a dispatch with no session reads by the grant set by hand");
    assert_eq!(got["item"]["id"], json!(confidential.id), "{got}");
    let list = dispatched_with_no_session(&surface, "workgraph_list", json!({}))
        .await
        .expect("the list");
    // An agent's list answers one short row for each item.
    assert_eq!(ids_of(&list["rows"]), both, "{list}");

    // A session: the read and the write of the item are each the answer of
    // an id that names nothing.
    let refusal_of = |tool: &'static str, arguments: Value| {
        let surface = &surface;
        async move {
            match dispatched(surface, SESSION_INSIDE, tool, arguments).await {
                Ok(answer) => panic!("{tool} answered a session: {answer}"),
                Err(meerkat_core::error::ToolError::ExecutionFailed { message }) => message,
                Err(other) => panic!("{tool} is not refused by the service: {other:?}"),
            }
        }
    };
    let calls = |id: &str| {
        vec![
            ("workgraph_get", json!({ "id": id })),
            (
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": confidential.revision,
                    "title": "renamed by a session",
                }),
            ),
        ]
    };
    for ((tool, named), (_, absent)) in calls(confidential.id.as_str())
        .into_iter()
        .zip(calls(ABSENT))
    {
        let refused = refusal_of(tool, named).await;
        let absent = refusal_of(tool, absent).await;
        assert!(absent.contains(ABSENT), "{tool}: {absent}");
        assert_eq!(
            refused.replace(confidential.id.as_str(), ABSENT),
            absent,
            "{tool} tells a session the item apart from absence"
        );
    }
    let now = host
        .get(None, None, confidential.id.clone())
        .await
        .expect("the host reads the item");
    assert_eq!(
        (now.revision, now.title.as_str()),
        (confidential.revision, CONFIDENTIAL_TITLE),
        "a refused write wrote nothing"
    );

    // No other read gives the session anything of the item.
    for tool in [
        "workgraph_list",
        "workgraph_ready",
        "workgraph_snapshot",
        "workgraph_events",
    ] {
        let answer = dispatched(&surface, SESSION_INSIDE, tool, json!({}))
            .await
            .unwrap_or_else(|error| panic!("{tool} was refused: {error:?}"))
            .to_string();
        assert!(answer.contains(public.id.as_str()), "{tool}: {answer}");
        for told in [confidential.id.as_str(), CONFIDENTIAL_TITLE, "finance"] {
            assert!(
                !answer.contains(told),
                "{tool} gives a session {told:?}: {answer}"
            );
        }
    }
}

/// An otherwise public close can name a private item in its readiness
/// facts. The event is judged as a whole, including the dependent.
async fn a_blockers_close_respects_the_dependents_audience_rows(scene: Scene) {
    let Scene {
        host,
        inside,
        outside,
        public,
        ..
    } = scene;
    let dependent = host
        .create_with_audience(request("private report"), audience())
        .await
        .expect("dependent");
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Blocks,
        from_id: public.id.clone(),
        to_id: dependent.id.clone(),
    })
    .await
    .expect("blocks");
    let before = outside
        .events(Default::default())
        .await
        .expect("outside events");
    host.close(meerkat_workgraph::CloseWorkItemRequest {
        id: public.id.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: public.revision,
        status: meerkat_workgraph::WorkStatus::Completed,
    })
    .await
    .expect("close public blocker");
    let events = inside
        .events(Default::default())
        .await
        .expect("inside events");
    let close = events.last().expect("last event");
    assert_eq!(close.item_id.as_ref(), Some(&public.id));
    assert_eq!(
        close.facts,
        vec![meerkat_workgraph::WorkGraphFact::ItemReady {
            item_id: dependent.id,
            item_revision: dependent.revision,
        }]
    );
    assert_eq!(
        outside
            .events(Default::default())
            .await
            .expect("outside events"),
        before
    );
}

// The rows over the shared scene, over both built-in stores.
on_both_stores!(
    a_blockers_close_respects_the_dependents_audience,
    a_blockers_close_respects_the_dependents_audience_in_the_sqlite_store,
    a_blockers_close_respects_the_dependents_audience_rows
);
on_both_stores!(
    a_reader_outside_a_named_audience_is_given_nothing_of_its_items,
    a_reader_outside_a_named_audience_is_given_nothing_of_its_items_in_the_sqlite_store,
    a_reader_outside_a_named_audience_is_given_nothing_of_its_items_rows
);
on_both_stores!(
    a_mutation_of_an_item_the_caller_is_not_given_is_the_answer_of_an_absent_id,
    a_mutation_of_an_item_the_caller_is_not_given_is_the_answer_of_an_absent_id_in_the_sqlite_store,
    a_mutation_of_an_item_the_caller_is_not_given_is_the_answer_of_an_absent_id_rows
);
on_both_stores!(
    an_audience_is_set_only_by_a_writer_its_host_authorized,
    an_audience_is_set_only_by_a_writer_its_host_authorized_in_the_sqlite_store,
    an_audience_is_set_only_by_a_writer_its_host_authorized_rows
);
on_both_stores!(
    a_readers_mark_pages_and_cursor_are_of_what_it_is_given,
    a_readers_mark_pages_and_cursor_are_of_what_it_is_given_in_the_sqlite_store,
    a_readers_mark_pages_and_cursor_are_of_what_it_is_given_rows
);
on_both_stores!(
    a_child_reads_its_parents_and_an_audience_of_its_own_decides,
    a_child_reads_its_parents_and_an_audience_of_its_own_decides_in_the_sqlite_store,
    a_child_reads_its_parents_and_an_audience_of_its_own_decides_rows
);
on_both_stores!(
    a_bound_caller_reads_as_its_host_says_and_as_nothing_else,
    a_bound_caller_reads_as_its_host_says_and_as_nothing_else_in_the_sqlite_store,
    a_bound_caller_reads_as_its_host_says_and_as_nothing_else_rows
);
on_both_stores!(a_parent_edge_under_an_audience_is_made_only_by_a_writer_its_host_authorized, a_parent_edge_under_an_audience_is_made_only_by_a_writer_its_host_authorized_in_the_sqlite_store, a_parent_edge_under_an_audience_is_made_only_by_a_writer_its_host_authorized_rows);
on_both_stores!(
    a_keyed_create_answers_nothing_of_an_item_the_caller_is_not_given,
    a_keyed_create_answers_nothing_of_an_item_the_caller_is_not_given_in_the_sqlite_store,
    a_keyed_create_answers_nothing_of_an_item_the_caller_is_not_given_rows
);

/// THE LINKS OF AN ITEM ARE ANSWERED AND COUNTED AS THE READER IS GIVEN THE
/// ITEMS AT THEIR OTHER ENDS. The public item has two links: one to the
/// confidential item and one to another public item. `workgraph_get` with
/// `include_links` answers the host and the reader inside the audience both
/// links and counts two. The reader outside is answered the link to the
/// public item only and its `links_total` counts one: the link to the
/// confidential item is neither answered nor counted, nothing says a link
/// was left out, and nothing of the confidential subtree is in the answer.
async fn the_links_of_an_item_are_answered_and_counted_as_the_reader_is_given_rows(scene: Scene) {
    let other = scene
        .host
        .create(request("a public item linked to the public one"))
        .await
        .expect("another public item");
    for from in [&scene.confidential.id, &other.id] {
        call(
            &scene.host,
            "workgraph_link",
            json!({ "kind": "blocks", "from_id": from, "to_id": scene.public.id }),
        )
        .await;
    }
    let read = |service: &WorkGraphService| {
        let (service, id) = (service.clone(), scene.public.id.clone());
        async move {
            call(
                &service,
                "workgraph_get",
                json!({ "id": id, "include_links": true }),
            )
            .await
        }
    };
    let both = sorted(vec![
        scene.confidential.id.as_str().to_string(),
        other.id.as_str().to_string(),
    ]);
    for (reader, service) in [
        ("the host", &scene.host),
        ("the reader inside", &scene.inside),
    ] {
        let answer = read(service).await;
        assert_eq!(ids_of(&answer["links"]), both, "{reader}: {answer}");
        assert_eq!(answer["links_total"], json!(2), "{reader}: {answer}");
    }
    let outside = read(&scene.outside).await;
    assert_eq!(
        ids_of(&outside["links"]),
        vec![other.id.as_str().to_string()],
        "{outside}"
    );
    assert_eq!(outside["links_total"], json!(1), "{outside}");
    assert_eq!(outside.get("links_truncated"), None, "{outside}");
    let text = outside.to_string();
    for mark in confidential_marks(&scene) {
        assert!(
            !text.contains(&mark),
            "the links of a public item give the reader outside {mark:?}: {text}"
        );
    }
}

on_both_stores!(
    the_links_of_an_item_are_answered_and_counted_as_the_reader_is_given,
    the_links_of_an_item_are_answered_and_counted_as_the_reader_is_given_in_the_sqlite_store,
    the_links_of_an_item_are_answered_and_counted_as_the_reader_is_given_rows
);

// An item's targets (a finish-by time kept beside the item) and named
// audiences. Every time below is made up for the rows.

const HIDDEN_FINISH: &str = "2031-07-04T05:06:07";
const PUBLIC_FINISH: &str = "2032-08-09T10:11:12";
const HIDDEN_DESCRIPTION: &str = "written while its reader was not given it";
const SHOWN_DESCRIPTION: &str = "rewritten, and then shown to its reader";

fn finish_by(at: &str) -> meerkat_workgraph::WorkItemTargets {
    serde_json::from_value(json!({ "finish_by": format!("{at}Z") })).expect("a target")
}

fn set_finish_by(at: &str) -> meerkat_workgraph::WorkItemTargetsUpdate {
    serde_json::from_value(json!({ "finish_by": { "op": "set", "value": format!("{at}Z") } }))
        .expect("a target update")
}

/// The host gives each item of the scene a finish-by target: one time on the
/// confidential item and its child, another on the public item.
async fn give_targets(scene: &mut Scene) {
    async fn target(host: &WorkGraphService, item: &WorkItem, at: &str) -> WorkItem {
        let request: UpdateWorkItemRequest = serde_json::from_value(json!({
            "id": item.id,
            "expected_revision": item.revision,
            "description": "has a finish-by target",
        }))
        .expect("an update request");
        let (item, targets) = host
            .update_with_targets(request, set_finish_by(at))
            .await
            .expect("the host sets the target")
            .into_parts();
        assert_eq!(targets, finish_by(at));
        item
    }
    scene.public = target(&scene.host, &scene.public, PUBLIC_FINISH).await;
    scene.confidential = target(&scene.host, &scene.confidential, HIDDEN_FINISH).await;
    scene.child = target(&scene.host, &scene.child, HIDDEN_FINISH).await;
}

/// A KEYED CREATE THAT CARRIES A TARGET ANSWERS NOTHING OF AN ITEM THE CALLER
/// IS NOT GIVEN. The keyed create with a target has its own admission; it
/// answers an existing item exactly as the keyed create without one does.
/// The reader outside the audience made an item under a key, with a target;
/// the host then made that item confidential. The same create by that
/// reader, the same with another target, and one with other content are
/// each refused as a key that is already used, with neither the item nor its
/// id. The reader inside the audience still gets the replay and the
/// conflict.
async fn a_keyed_create_with_a_target_answers_nothing_of_an_item_the_caller_is_not_given_rows(
    scene: Scene,
) {
    let key = || admission_key("the-quarterly-item-with-a-target");
    let made = match scene
        .outside
        .create_idempotent_with_targets(
            key(),
            request("made under a key"),
            finish_by(PUBLIC_FINISH),
        )
        .await
        .expect("the keyed create")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Created(item) => item,
        other => panic!("expected a created item, got {other:?}"),
    };
    scene
        .host
        .set_audience(None, None, made.id.clone(), made.revision, Some(audience()))
        .await
        .expect("the host makes the item confidential");

    for (title, at) in [
        ("made under a key", PUBLIC_FINISH),
        ("made under a key", HIDDEN_FINISH),
        ("another request under the same key", PUBLIC_FINISH),
    ] {
        let answer = scene
            .outside
            .create_idempotent_with_targets(key(), request(title), finish_by(at))
            .await;
        match &answer {
            Err(WorkGraphError::Conflict(message)) => {
                assert!(
                    !message.contains(made.id.as_str()),
                    "the refusal names the item: {message}"
                );
            }
            other => panic!("expected the key refused as used, got {other:?}"),
        }
    }

    // The reader inside the audience is answered as before.
    match scene
        .inside
        .create_idempotent_with_targets(
            key(),
            request("made under a key"),
            finish_by(PUBLIC_FINISH),
        )
        .await
        .expect("the replay")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Replayed(item) => assert_eq!(item.id, made.id),
        other => panic!("expected the replay, got {other:?}"),
    }
    match scene
        .inside
        .create_idempotent_with_targets(
            key(),
            request("made under a key"),
            finish_by(HIDDEN_FINISH),
        )
        .await
        .expect("the conflict")
    {
        meerkat_workgraph::WorkAdmissionOutcome::Conflict {
            existing_item_id, ..
        } => assert_eq!(existing_item_id, made.id),
        other => panic!("expected the conflict, got {other:?}"),
    }
}

/// AN ITEM VALUE A CALLER HANDS IN IS ANSWERED NO TARGET OF AN ITEM THE
/// CALLER IS NOT GIVEN. The readers of an item's targets that take an item
/// value (`item_targets`, `item_view`, `item_views`, `goal_view`) take the
/// caller's word for the item. The reader outside the audience hands in
/// values that name the confidential item and its child: each answers no
/// target, as an id the store does not hold does, and the public item
/// answers its own. A value that claims an audience its reader is in is
/// still the caller's word: the store decides from the id. The reader
/// inside the audience is answered every target.
async fn an_item_value_a_caller_hands_in_is_answered_no_target_of_an_item_it_is_not_given_rows(
    mut scene: Scene,
) {
    give_targets(&mut scene).await;
    let values = [
        scene.public.clone(),
        scene.confidential.clone(),
        scene.child.clone(),
    ];
    let none = meerkat_workgraph::WorkItemTargets::none;

    assert_eq!(
        scene
            .inside
            .item_targets(&values)
            .await
            .expect("the targets"),
        vec![
            finish_by(PUBLIC_FINISH),
            finish_by(HIDDEN_FINISH),
            finish_by(HIDDEN_FINISH)
        ],
    );
    assert_eq!(
        scene
            .outside
            .item_targets(&values)
            .await
            .expect("the targets"),
        vec![finish_by(PUBLIC_FINISH), none(), none()],
        "a value handed in answers a target of an item its caller is not given"
    );
    let made_up: WorkItem = {
        let mut value = serde_json::to_value(&scene.public).expect("an item as a value");
        value["id"] = json!(ABSENT);
        serde_json::from_value(value).expect("an item value")
    };
    assert_eq!(
        scene
            .outside
            .item_targets(std::slice::from_ref(&made_up))
            .await
            .expect("the targets of an id that names nothing"),
        vec![none()],
    );

    let goal = scene
        .host
        .create_goal(
            serde_json::from_value(json!({
                "title": "a goal of the host's",
                "target": {
                    "kind": "session",
                    "session_id": "019e63c2-0000-7000-8000-0000000000b7",
                },
                "mode": "review",
                "completion_policy": { "kind": "self_attest" },
                "delegated_authority": "add_evidence",
                "projection_policy": { "max_text_chars": 4096 },
            }))
            .expect("a goal request"),
        )
        .await
        .expect("the goal");
    for hidden in [&scene.confidential, &scene.child] {
        let view = scene
            .outside
            .item_view(hidden.clone())
            .await
            .expect("the view");
        assert_eq!(view.targets, none(), "item_view");
        let views = scene
            .outside
            .item_views(vec![hidden.clone()])
            .await
            .expect("the views");
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].targets, none(), "item_views");
        let paired = scene
            .outside
            .goal_view(hidden.clone(), goal.attention.clone())
            .await
            .expect("the goal view");
        assert_eq!(paired.item.targets, none(), "goal_view");
        let inside = scene
            .inside
            .item_view(hidden.clone())
            .await
            .expect("the view of the reader inside");
        assert_eq!(inside.targets, finish_by(HIDDEN_FINISH));
    }

    // The value's own word about its audience decides nothing. A reader in
    // another audience hands in the confidential item's id under a value
    // that says the item is in the reader's audience.
    let ops = WorkAudience::new("ops").expect("an audience name");
    let in_ops = scene
        .host
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::member_of([ops]));
    let forged: WorkItem = {
        let mut value = serde_json::to_value(&scene.confidential).expect("an item as a value");
        assert_eq!(value["machine_state"]["audience"], json!("finance"));
        value["machine_state"]["audience"] = json!("ops");
        serde_json::from_value(value).expect("an item value")
    };
    assert_eq!(
        forged
            .audience()
            .expect("the value's audience")
            .map(|audience| audience.to_string()),
        Some("ops".to_string())
    );
    assert_eq!(
        in_ops
            .item_targets(std::slice::from_ref(&forged))
            .await
            .expect("the targets"),
        vec![none()],
        "a value that claims the reader's audience is answered the item's target"
    );
}

/// A READER OUTSIDE AN AUDIENCE IS ANSWERED NO TARGET OF ITS ITEMS. Every
/// answer that carries an item carries its targets beside it, and so does an
/// event that carries its item. For the reader outside the audience the
/// list, the ready list, the snapshot and the event feed hold neither the
/// confidential items nor their finish-by time, through the tool entry, and
/// the first three through the service's own readers too; a get of each,
/// and an update that names a target for each, are the answers the same
/// calls get for a made-up id, and no target moved; and the status of a
/// confidential goal is the answer its released read gives. The public item
/// is answered with its own target.
async fn a_reader_outside_an_audience_is_answered_no_target_of_its_items_rows(mut scene: Scene) {
    give_targets(&mut scene).await;
    let marks = confidential_marks(&scene);
    let nothing_hidden = |what: &str, answer: &str| {
        assert!(
            !answer.contains(HIDDEN_FINISH),
            "{what} carries the confidential items' finish-by time: {answer}"
        );
        for mark in &marks {
            assert!(!answer.contains(mark), "{what} carries {mark}: {answer}");
        }
    };

    // Through the tool entry. An item's targets ride in its events too (the
    // store records them beside the item an event carries), so the event
    // feed is read here with the item reads: a target is withheld with the
    // events of an item the reader is not given.
    for tool in [
        "workgraph_list",
        "workgraph_ready",
        "workgraph_snapshot",
        "workgraph_events",
    ] {
        let outside = call(&scene.outside, tool, json!({})).await.to_string();
        nothing_hidden(tool, &outside);
        if tool != "workgraph_ready" {
            assert!(
                outside.contains(PUBLIC_FINISH),
                "{tool} answers the public item's target: {outside}"
            );
            let inside = call(&scene.inside, tool, json!({})).await.to_string();
            assert!(
                inside.contains(HIDDEN_FINISH),
                "{tool} answers the reader inside the confidential items' target: {inside}"
            );
        }
    }
    let with_a_target = |id: &str| {
        json!({
            "id": id,
            "expected_revision": 1,
            "finish_by": { "op": "set", "value": format!("{PUBLIC_FINISH}Z") },
        })
    };
    let clearing =
        |id: &str| json!({ "id": id, "expected_revision": 1, "finish_by": { "op": "clear" } });
    for hidden in [&scene.confidential, &scene.child] {
        let id = hidden.id.as_str();
        for (tool, named, absent) in [
            (
                "workgraph_get",
                json!({ "id": id }),
                json!({ "id": ABSENT }),
            ),
            ("workgraph_update", with_a_target(id), with_a_target(ABSENT)),
            ("workgraph_update", clearing(id), clearing(ABSENT)),
        ] {
            let error = refused(&scene.outside, tool, named).await;
            let absent = refused(&scene.outside, tool, absent).await;
            assert!(
                format!("{absent:?}").contains(ABSENT),
                "{tool} refuses a made-up id for being absent: {absent:?}"
            );
            assert_eq!(
                spelled_absent(&error, id),
                format!("{absent:?}"),
                "{tool} tells an item the caller is not given apart from absence"
            );
        }
    }
    assert_eq!(
        scene
            .host
            .item_targets(&[scene.confidential.clone(), scene.child.clone()])
            .await
            .expect("the targets as the host reads them"),
        vec![finish_by(HIDDEN_FINISH), finish_by(HIDDEN_FINISH)],
        "a refused update moved a target"
    );

    // Through the service's own readers.
    let listed = scene
        .outside
        .list_page_views(WorkItemFilter::default())
        .await
        .expect("the list");
    nothing_hidden(
        "list_page_views",
        &serde_json::to_string(&listed).expect("the list as text"),
    );
    let ready = scene
        .outside
        .ready_page_views(meerkat_workgraph::ReadyWorkFilter::default())
        .await
        .expect("the ready list");
    nothing_hidden(
        "ready_page_views",
        &serde_json::to_string(&ready).expect("the ready list as text"),
    );
    let snapshot = scene
        .outside
        .snapshot_views(meerkat_workgraph::WorkGraphSnapshotFilter::default())
        .await
        .expect("the snapshot");
    nothing_hidden(
        "snapshot_views",
        &serde_json::to_string(&snapshot).expect("the snapshot as text"),
    );
    for hidden in [&scene.confidential, &scene.child] {
        let viewed = scene
            .outside
            .get_view(None, None, hidden.id.clone())
            .await
            .expect_err("a view of an item the reader is not given");
        let read = scene
            .outside
            .get(None, None, hidden.id.clone())
            .await
            .expect_err("a get of an item the reader is not given");
        assert_eq!(format!("{viewed:?}"), format!("{read:?}"));
        nothing_hidden(
            "get_view",
            &format!("{viewed:?}").replace(hidden.id.as_str(), ""),
        );
    }

    // A confidential goal's status.
    let goal = scene
        .host
        .create_goal_with_targets(
            serde_json::from_value(json!({
                "title": "close the acquisition",
                "target": {
                    "kind": "session",
                    "session_id": "019e63c2-0000-7000-8000-0000000000b8",
                },
                "mode": "review",
                "completion_policy": { "kind": "self_attest" },
                "delegated_authority": "add_evidence",
                "projection_policy": { "max_text_chars": 4096 },
            }))
            .expect("a goal request"),
            finish_by(HIDDEN_FINISH),
        )
        .await
        .expect("the goal");
    scene
        .host
        .set_audience(
            None,
            None,
            goal.item.item.id.clone(),
            goal.item.item.revision,
            Some(audience()),
        )
        .await
        .expect("the goal in finance");
    let status = || {
        serde_json::from_value::<meerkat_workgraph::GoalStatusRequest>(
            json!({ "binding_id": goal.attention.binding_id }),
        )
        .expect("a status request")
    };
    let inside = scene
        .inside
        .goal_status_view(status())
        .await
        .expect("the status for the reader inside");
    assert_eq!(inside.item.targets, finish_by(HIDDEN_FINISH));
    let viewed = scene
        .outside
        .goal_status_view(status())
        .await
        .expect_err("the status of a goal the reader is not given");
    let read = scene
        .outside
        .goal_status(status())
        .await
        .expect_err("the released status of a goal the reader is not given");
    assert_eq!(format!("{viewed:?}"), format!("{read:?}"));
    assert!(!format!("{viewed:?}").contains(HIDDEN_FINISH), "{viewed:?}");
}

/// A host's store that keeps audiences and targets, with one thing added
/// for the rows below: the first time the targets are read apart from their
/// items, the host has just moved one item into another audience and given
/// it another target. It counts the reads of targets apart.
///
/// `reads_at_once` is the kind of store: one that answers an item with its
/// targets from one read of the store it wraps and says so, or one that
/// leaves the trait's reads with targets as they are provided, the items
/// and then their targets. `observes` is whether it gives an observation of
/// a namespace or only its lists.
///
/// `after` is the other order, for the rows of an item shown during a read:
/// the first time the targets are read apart, and after that read has its
/// answer, the host gives one item another target and then moves it into
/// another audience.
///
/// `after_item` is that order for an item with no audience of its own: the
/// first time the store answers one item with its targets, and after that
/// read has its answer, the host rewrites the item, gives it another target
/// and then moves its parent into another audience. `before_item` is the
/// first order at that read: the first time the store is asked for one item
/// with its targets, and before it reads, the host has just moved the item
/// into another audience and given it another target. `then_at` is which
/// read of targets apart `then` lands before: the first, unless a row says
/// otherwise. `after_at` is which read of targets apart `after` lands
/// after: the first, unless a row says otherwise.
struct HiddenBeforeTheTargetsAreReadApart {
    rows: Arc<dyn WorkGraphStore>,
    reads_at_once: bool,
    observes: bool,
    then: tokio::sync::Mutex<Option<(WorkGraphService, WorkItem, WorkAudience)>>,
    then_at: usize,
    after: tokio::sync::Mutex<Option<(WorkGraphService, WorkItem, WorkAudience)>>,
    after_at: std::sync::atomic::AtomicUsize,
    after_item: tokio::sync::Mutex<Option<(WorkGraphService, WorkItem, WorkItem, WorkAudience)>>,
    before_item: tokio::sync::Mutex<Option<(WorkGraphService, WorkItem, WorkAudience)>>,
    reads_apart: std::sync::atomic::AtomicUsize,
}

impl HiddenBeforeTheTargetsAreReadApart {
    /// The store over `rows`, of the kind named, with nothing set to happen.
    fn over(rows: Arc<dyn WorkGraphStore>, reads_at_once: bool, observes: bool) -> Self {
        Self {
            rows,
            reads_at_once,
            observes,
            then: tokio::sync::Mutex::new(None),
            then_at: 1,
            after: tokio::sync::Mutex::new(None),
            after_at: std::sync::atomic::AtomicUsize::new(1),
            after_item: tokio::sync::Mutex::new(None),
            before_item: tokio::sync::Mutex::new(None),
            reads_apart: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn reads_apart(&self) -> usize {
        self.reads_apart.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The host moves `item` into `into` and gives it another target: what
    /// `then` and `before_item` set to happen.
    async fn hide(
        host: WorkGraphService,
        item: WorkItem,
        into: WorkAudience,
    ) -> Result<(), WorkGraphError> {
        let hidden = host
            .set_audience(None, None, item.id.clone(), item.revision, Some(into))
            .await?;
        let request: UpdateWorkItemRequest = serde_json::from_value(json!({
            "id": hidden.id,
            "expected_revision": hidden.revision,
            "description": "hidden, and given another target",
        }))
        .map_err(|error| WorkGraphError::Store(error.to_string()))?;
        host.update_with_targets(request, set_finish_by(HIDDEN_FINISH))
            .await?;
        Ok(())
    }

    /// One item is about to be read with its targets. The first time, with
    /// `before_item` set: the host has just hidden it.
    async fn the_item_is_about_to_be_read(&self) -> Result<(), WorkGraphError> {
        if let Some((host, item, into)) = self.before_item.lock().await.take() {
            Self::hide(host, item, into).await?;
        }
        Ok(())
    }

    /// One item was read. The first time, with `after_item` set: the host
    /// rewrites the child, gives it another target and moves the parent.
    async fn the_item_was_read(&self) -> Result<(), WorkGraphError> {
        if let Some((host, child, parent, into)) = self.after_item.lock().await.take() {
            let request: UpdateWorkItemRequest = serde_json::from_value(json!({
                "id": child.id,
                "expected_revision": child.revision,
                "description": SHOWN_DESCRIPTION,
            }))
            .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            host.update_with_targets(request, set_finish_by(PUBLIC_FINISH))
                .await?;
            host.set_audience(None, None, parent.id.clone(), parent.revision, Some(into))
                .await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl WorkGraphStore for HiddenBeforeTheTargetsAreReadApart {
    fn kind(&self) -> WorkGraphStoreKind {
        self.rows.kind()
    }

    // The wrapped store is told what the host states of the attention
    // ledger: a store that wraps another forwards it.
    fn attention_ledger_host_stated(
        &self,
        statement: &meerkat_workgraph::AttentionLedgerHostStart,
    ) {
        self.rows.attention_ledger_host_stated(statement);
    }

    fn keeps_audiences(&self) -> bool {
        self.rows.keeps_audiences()
    }

    fn keeps_item_targets(&self) -> bool {
        self.rows.keeps_item_targets()
    }

    fn reads_items_with_their_targets_at_once(&self) -> bool {
        self.reads_at_once && self.rows.reads_items_with_their_targets_at_once()
    }

    async fn get_store_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.rows.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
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
        self.rows.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.rows.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: chrono::DateTime<chrono::Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.rows.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.rows.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.rows.list_events(filter).await
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(chrono::DateTime<chrono::Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        if !self.observes {
            return Err(WorkGraphError::UnsupportedBackend(
                "a store with no observation of a namespace".to_string(),
            ));
        }
        self.rows.read_namespace_graph(realm_id, namespace).await
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<meerkat_workgraph::WorkGraphNamespaceRead, WorkGraphError> {
        if !self.observes {
            return Err(WorkGraphError::UnsupportedBackend(
                "a store with no observation of a namespace".to_string(),
            ));
        }
        self.rows.read_namespace_snapshot(realm_id, namespace).await
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &meerkat_workgraph::WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .get_attention(realm_id, namespace, binding_id)
            .await
    }

    // The targets apart from their items: the read a write can land before.
    async fn read_item_targets(
        &self,
        items: &[meerkat_workgraph::WorkItemRef],
    ) -> Result<Vec<meerkat_workgraph::WorkItemTargets>, WorkGraphError> {
        let read = self
            .reads_apart
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if read == self.then_at
            && let Some((host, item, into)) = self.then.lock().await.take()
        {
            Self::hide(host, item, into).await?;
        }
        let targets = self.rows.read_item_targets(items).await?;
        if read == self.after_at.load(std::sync::atomic::Ordering::SeqCst)
            && let Some((host, item, into)) = self.after.lock().await.take()
        {
            let request: UpdateWorkItemRequest = serde_json::from_value(json!({
                "id": item.id,
                "expected_revision": item.revision,
                "description": SHOWN_DESCRIPTION,
            }))
            .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let (changed, _) = host
                .update_with_targets(request, set_finish_by(PUBLIC_FINISH))
                .await?
                .into_parts();
            host.set_audience(None, None, changed.id.clone(), changed.revision, Some(into))
                .await?;
        }
        Ok(targets)
    }

    // The four reads with targets: from one read of the store it wraps, or,
    // for the other kind of store, what the trait provides: the items, then
    // their targets, each through this store.
    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, meerkat_workgraph::WorkItemTargets)>, WorkGraphError> {
        self.the_item_is_about_to_be_read().await?;
        if self.reads_at_once {
            let read = self
                .rows
                .get_item_with_targets(realm_id, namespace, id)
                .await?;
            self.the_item_was_read().await?;
            return Ok(read);
        }
        let Some(item) = self.get_item(realm_id, namespace, id).await? else {
            return Ok(None);
        };
        let targets = self
            .read_item_targets(&refs_of(std::slice::from_ref(&item)))
            .await?
            .pop()
            .unwrap_or_default();
        self.the_item_was_read().await?;
        Ok(Some((item, targets)))
    }

    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<meerkat_workgraph::WorkItemTargets>), WorkGraphError> {
        if self.reads_at_once {
            return self.rows.list_items_with_targets(filter).await;
        }
        let items = self.list_items(filter).await?;
        let targets = self.read_item_targets(&refs_of(&items)).await?;
        Ok((items, targets))
    }

    async fn read_namespace_graph_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            chrono::DateTime<chrono::Utc>,
            Vec<WorkItem>,
            Vec<meerkat_workgraph::WorkItemTargets>,
            Vec<WorkEdge>,
        ),
        WorkGraphError,
    > {
        if self.reads_at_once {
            return self
                .rows
                .read_namespace_graph_with_targets(realm_id, namespace)
                .await;
        }
        let (observed_at, items, edges) = self.read_namespace_graph(realm_id, namespace).await?;
        let targets = self.read_item_targets(&refs_of(&items)).await?;
        Ok((observed_at, items, targets, edges))
    }

    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            meerkat_workgraph::WorkGraphNamespaceRead,
            Vec<meerkat_workgraph::WorkItemTargets>,
        ),
        WorkGraphError,
    > {
        if self.reads_at_once {
            return self
                .rows
                .read_namespace_snapshot_with_targets(realm_id, namespace)
                .await;
        }
        let read = self.read_namespace_snapshot(realm_id, namespace).await?;
        let targets = self.read_item_targets(&refs_of(&read.items)).await?;
        Ok((read, targets))
    }
}

fn refs_of(items: &[WorkItem]) -> Vec<meerkat_workgraph::WorkItemRef> {
    items
        .iter()
        .map(|item| meerkat_workgraph::WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        })
        .collect()
}

/// A TARGET IS NOT ANSWERED FOR AN ITEM HIDDEN BETWEEN TWO READS. On a store
/// that answers an item with its targets from one read, the readers that
/// answer an item with its targets (the get, the list, the ready list and
/// the snapshot views) read both in that one read and judge the item it
/// answered. None of them reads the targets apart, so no read other than
/// the one the item was judged on answers a target, and the item here is
/// answered with the target it had while its reader was given it.
/// A reader that takes an item its caller holds does read the targets
/// apart; the host hides the item and gives it another target before that
/// read answers, and the reader, judged by the item's id, is answered no
/// target.
#[tokio::test]
async fn a_target_is_not_answered_for_an_item_hidden_between_two_reads() {
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience()]));
    let (item, _) = host
        .create_with_targets(request(PUBLIC_TITLE), finish_by(PUBLIC_FINISH))
        .await
        .expect("the item, with its target")
        .into_parts();
    let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(
        Arc::clone(&rows),
        true,
        true,
    ));
    *store.then.lock().await = Some((host.clone(), item.clone(), audience()));
    let outside = WorkGraphService::with_scope(
        Arc::clone(&store) as Arc<dyn WorkGraphStore>,
        REALM,
        WorkNamespace::default(),
    )
    .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());

    // One store read for an item and its targets: the item is given at that
    // read, with the target it has then.
    let view = outside
        .get_view(None, None, item.id.clone())
        .await
        .expect("the item, given at this read");
    assert_eq!(
        view.targets,
        finish_by(PUBLIC_FINISH),
        "the get view answered a target written after its item was hidden"
    );
    let listed = serde_json::to_string(
        &outside
            .list_page_views(WorkItemFilter::default())
            .await
            .expect("the list"),
    )
    .expect("the list as text");
    let ready = serde_json::to_string(
        &outside
            .ready_page_views(meerkat_workgraph::ReadyWorkFilter::default())
            .await
            .expect("the ready list"),
    )
    .expect("the ready list as text");
    let snapshot = serde_json::to_string(
        &outside
            .snapshot_views(meerkat_workgraph::WorkGraphSnapshotFilter::default())
            .await
            .expect("the snapshot"),
    )
    .expect("the snapshot as text");
    for (what, answer) in [
        ("the list", &listed),
        ("the ready list", &ready),
        ("the snapshot", &snapshot),
    ] {
        assert!(
            answer.contains(PUBLIC_FINISH),
            "{what} holds the item's target: {answer}"
        );
        assert!(!answer.contains(HIDDEN_FINISH), "{what}: {answer}");
    }
    assert_eq!(
        store.reads_apart(),
        0,
        "a view read the targets apart from its items"
    );
    assert!(
        store.then.lock().await.is_some(),
        "the item was hidden during a view's read"
    );

    // A reader of an item its caller holds reads the targets apart. The
    // item is hidden, and given another target, before that read answers.
    let held = outside
        .item_view(item.clone())
        .await
        .expect("the view of an item the caller holds");
    assert_eq!(store.reads_apart(), 1);
    assert!(
        store.then.lock().await.is_none(),
        "the item was not hidden during the read of its targets"
    );
    assert_eq!(
        held.targets,
        meerkat_workgraph::WorkItemTargets::none(),
        "an item hidden before its targets were read is answered with its target"
    );

    // The item is in the audience now, with the target the host gave it.
    outside
        .get_view(None, None, item.id.clone())
        .await
        .expect_err("the hidden item");
    assert_eq!(
        host.item_targets(std::slice::from_ref(&item))
            .await
            .expect("the targets as the host reads them"),
        vec![finish_by(HIDDEN_FINISH)],
    );
}

/// One scene of the row below: an item in the audience "ops", with a target,
/// in a store that reads its items and then their targets; and a reader in
/// "ops". The first time the store reads targets apart, its host moves the
/// item into "finance" and gives it another target.
async fn a_store_that_reads_targets_apart(
    observes: bool,
) -> (
    Arc<HiddenBeforeTheTargetsAreReadApart>,
    WorkGraphService,
    WorkItem,
) {
    let ops = WorkAudience::new("ops").expect("an audience name");
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), ops.clone()]));
    let made = host
        .create_with_audience(request(PUBLIC_TITLE), ops.clone())
        .await
        .expect("the item, in ops");
    let with_a_target: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": made.id,
        "expected_revision": made.revision,
        "description": "has a finish-by target",
    }))
    .expect("an update request");
    let (item, _) = host
        .update_with_targets(with_a_target, set_finish_by(PUBLIC_FINISH))
        .await
        .expect("the item's target")
        .into_parts();
    let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(
        rows, false, observes,
    ));
    *store.then.lock().await = Some((host, item.clone(), audience()));
    let in_ops = WorkGraphService::with_scope(
        Arc::clone(&store) as Arc<dyn WorkGraphStore>,
        REALM,
        WorkNamespace::default(),
    )
    .with_audience_grant(WorkGraphAudienceGrant::member_of([ops]));
    (store, in_ops, item)
}

// A STORE THAT READS ITS ITEMS AND THEN THEIR TARGETS IS JUDGED AFTER BOTH.
// A store of a host's own may keep audiences and targets and leave the
// reads with targets as the trait provides them: the items, then their
// targets. An item moved out of its reader's audience between the two
// would be judged as the first read held it and answered with the target
// of the second. For such a store the service judges on a read made after
// the targets were read. In the four rows below the item is in "ops" with a
// target, its reader is in "ops", and during the view's read the host moves
// the item into "finance" and gives it another target: the get view answers
// an id that names nothing, and the list, ready and snapshot views hold
// neither the item nor the later target. A store with no observation of a
// namespace has the get and the list views; one with an observation has
// all four. One row for each view, so that each is seen to hold on its own.

/// What the four rows below hold of an answer made while the item was moved.
fn moved_item_is_withheld(what: &str, observes: bool, answer: &str, item: &WorkItem) {
    assert!(
        !answer.contains(item.id.as_str()),
        "{what}, observes {observes}: holds an item moved out of its reader's audience \
         during the read: {answer}"
    );
    assert!(
        !answer.contains(HIDDEN_FINISH),
        "{what}, observes {observes}: holds the target the item was given after the move: \
         {answer}"
    );
}

/// The scene's move happened during the read: without it a row holds nothing.
async fn item_was_moved(store: &HiddenBeforeTheTargetsAreReadApart, what: &str, observes: bool) {
    assert!(
        store.then.lock().await.is_none(),
        "{what}, observes {observes}: the item was not moved during the read"
    );
}

/// The get view, on both kinds of such a store. With nothing moved, the
/// reader in the audience is answered the item with its target.
#[tokio::test]
async fn a_store_that_reads_its_items_and_then_their_targets_is_judged_after_both_on_get() {
    for observes in [false, true] {
        let (store, in_ops, item) = a_store_that_reads_targets_apart(observes).await;
        *store.then.lock().await = None;
        let view = in_ops
            .get_view(None, None, item.id.clone())
            .await
            .expect("the item, in its reader's audience");
        assert_eq!(view.targets, finish_by(PUBLIC_FINISH));

        let (store, in_ops, item) = a_store_that_reads_targets_apart(observes).await;
        let answer = in_ops.get_view(None, None, item.id.clone()).await;
        item_was_moved(&store, "the get view", observes).await;
        match answer {
            Err(error) => moved_item_is_withheld(
                "the get view",
                observes,
                &format!("{error:?}").replace(item.id.as_str(), ""),
                &item,
            ),
            Ok(view) => panic!(
                "the get view, observes {observes}: answered an item moved out of its \
                 reader's audience during the read: {view:?}"
            ),
        }
    }
}

/// The list view, on both kinds of such a store. With nothing moved, the
/// reader in the audience is answered the item with its target.
#[tokio::test]
async fn a_store_that_reads_its_items_and_then_their_targets_is_judged_after_both_on_list() {
    for observes in [false, true] {
        let (store, in_ops, item) = a_store_that_reads_targets_apart(observes).await;
        *store.then.lock().await = None;
        let listed = serde_json::to_string(
            &in_ops
                .list_page_views(WorkItemFilter::default())
                .await
                .expect("the list"),
        )
        .expect("the list as text");
        assert!(
            listed.contains(item.id.as_str()) && listed.contains(PUBLIC_FINISH),
            "{listed}"
        );

        let (store, in_ops, item) = a_store_that_reads_targets_apart(observes).await;
        let listed = serde_json::to_string(
            &in_ops
                .list_page_views(WorkItemFilter::default())
                .await
                .expect("the list"),
        )
        .expect("the list as text");
        item_was_moved(&store, "the list view", observes).await;
        moved_item_is_withheld("the list view", observes, &listed, &item);
    }
}

/// The ready view, which reads an observation of the namespace.
#[tokio::test]
async fn a_store_that_reads_its_items_and_then_their_targets_is_judged_after_both_on_ready() {
    let (store, in_ops, item) = a_store_that_reads_targets_apart(true).await;
    let ready = serde_json::to_string(
        &in_ops
            .ready_page_views(meerkat_workgraph::ReadyWorkFilter::default())
            .await
            .expect("the ready list"),
    )
    .expect("the ready list as text");
    item_was_moved(&store, "the ready view", true).await;
    moved_item_is_withheld("the ready view", true, &ready, &item);
}

/// The snapshot view, which reads an observation of the namespace.
#[tokio::test]
async fn a_store_that_reads_its_items_and_then_their_targets_is_judged_after_both_on_snapshot() {
    let (store, in_ops, item) = a_store_that_reads_targets_apart(true).await;
    let snapshot = serde_json::to_string(
        &in_ops
            .snapshot_views(meerkat_workgraph::WorkGraphSnapshotFilter::default())
            .await
            .expect("the snapshot"),
    )
    .expect("the snapshot as text");
    item_was_moved(&store, "the snapshot view", true).await;
    moved_item_is_withheld("the snapshot view", true, &snapshot, &item);
}

// AN ITEM SHOWN AFTER ITS TARGETS WERE READ IS NOT ANSWERED WITH WHAT IT HELD
// HIDDEN. The other order, on the same kind of store. The item is in
// "finance" with a description and a target written there, and its reader
// is in "ops". During the view's read, after the store has read the item
// and its target, the host rewrites the description, gives the item another
// target and moves it into "ops". A read judged only after the targets were
// read would take the item as given and answer what was read of it before:
// the description and the target it held while its reader was not given it.
// The service takes such a store's rows from the read that answered them
// and gives the reader a row only when both that read and one made after
// the targets were read give it. One row for each view.

/// One scene of the four rows below: the item, hidden from the reader in
/// "ops", in a store that reads its items and then their targets. The first
/// time the store reads targets apart, and after that read has its answer,
/// its host rewrites the description, gives the item another target and
/// moves it into "ops".
async fn a_store_that_shows_an_item_after_its_targets_were_read(
    observes: bool,
) -> (
    Arc<HiddenBeforeTheTargetsAreReadApart>,
    WorkGraphService,
    WorkItem,
) {
    a_store_of_a_kind_that_shows_an_item_after_its_targets_were_read(false, observes).await
}

/// That scene in either kind of store: one that reads an item with its
/// targets at once and says so, or one that reads them apart.
async fn a_store_of_a_kind_that_shows_an_item_after_its_targets_were_read(
    reads_at_once: bool,
    observes: bool,
) -> (
    Arc<HiddenBeforeTheTargetsAreReadApart>,
    WorkGraphService,
    WorkItem,
) {
    let ops = WorkAudience::new("ops").expect("an audience name");
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), ops.clone()]));
    let made = host
        .create_with_audience(request(PUBLIC_TITLE), audience())
        .await
        .expect("the item, in finance");
    let written_hidden: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": made.id,
        "expected_revision": made.revision,
        "description": HIDDEN_DESCRIPTION,
    }))
    .expect("an update request");
    let (item, _) = host
        .update_with_targets(written_hidden, set_finish_by(HIDDEN_FINISH))
        .await
        .expect("the item's target")
        .into_parts();
    let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(
        rows,
        reads_at_once,
        observes,
    ));
    *store.after.lock().await = Some((host, item.clone(), ops.clone()));
    let in_ops = WorkGraphService::with_scope(
        Arc::clone(&store) as Arc<dyn WorkGraphStore>,
        REALM,
        WorkNamespace::default(),
    )
    .with_audience_grant(WorkGraphAudienceGrant::member_of([ops]));
    (store, in_ops, item)
}

/// What the four rows below hold of an answer made while the item was shown.
fn nothing_held_hidden_is_answered(what: &str, observes: bool, answer: &str) {
    assert!(
        !answer.contains(HIDDEN_FINISH),
        "{what}, observes {observes}: holds the target the item had while its reader was \
         not given it: {answer}"
    );
    assert!(
        !answer.contains(HIDDEN_DESCRIPTION),
        "{what}, observes {observes}: holds the description the item had while its reader \
         was not given it: {answer}"
    );
}

/// The scene's change happened during the read, and the reader is given the
/// item after it, with what its host wrote last: without both a row holds
/// nothing.
async fn item_was_shown(
    store: &HiddenBeforeTheTargetsAreReadApart,
    in_ops: &WorkGraphService,
    item: &WorkItem,
    what: &str,
    observes: bool,
) {
    assert!(
        store.after.lock().await.is_none(),
        "{what}, observes {observes}: the item was not shown during the read"
    );
    let shown = serde_json::to_string(
        &in_ops
            .get_view(None, None, item.id.clone())
            .await
            .expect("the item, shown to its reader"),
    )
    .expect("the view as text");
    assert!(
        shown.contains(PUBLIC_FINISH) && shown.contains(SHOWN_DESCRIPTION),
        "{what}, observes {observes}: {shown}"
    );
    nothing_held_hidden_is_answered("the get view after the read", observes, &shown);
}

/// The get view, on both kinds of such a store. The get judges before it
/// reads: an item its reader is not given then is refused with nothing read
/// of it, so nothing is shown during a read here; were the item read, the
/// rest of the row holds as for the other views.
#[tokio::test]
async fn an_item_shown_after_its_targets_were_read_is_not_answered_with_what_it_held_hidden_on_get()
{
    for observes in [false, true] {
        let (store, in_ops, item) =
            a_store_that_shows_an_item_after_its_targets_were_read(observes).await;
        let answered = in_ops.get_view(None, None, item.id.clone()).await;
        let answer = match &answered {
            Ok(view) => serde_json::to_string(view).expect("the view as text"),
            Err(error) => format!("{error:?}"),
        };
        nothing_held_hidden_is_answered("the get view", observes, &answer);
        if store.after.lock().await.is_some() {
            assert!(
                answered.is_err(),
                "the get view, observes {observes}: answered an item its store did not \
                 read: {answer}"
            );
        } else {
            item_was_shown(&store, &in_ops, &item, "the get view", observes).await;
        }
    }
}

/// The list view, on both kinds of such a store.
#[tokio::test]
async fn an_item_shown_after_its_targets_were_read_is_not_answered_with_what_it_held_hidden_on_list()
 {
    for observes in [false, true] {
        let (store, in_ops, item) =
            a_store_that_shows_an_item_after_its_targets_were_read(observes).await;
        let listed = serde_json::to_string(
            &in_ops
                .list_page_views(WorkItemFilter::default())
                .await
                .expect("the list"),
        )
        .expect("the list as text");
        item_was_shown(&store, &in_ops, &item, "the list view", observes).await;
        nothing_held_hidden_is_answered("the list view", observes, &listed);
    }
}

/// The ready view, which reads an observation of the namespace.
#[tokio::test]
async fn an_item_shown_after_its_targets_were_read_is_not_answered_with_what_it_held_hidden_on_ready()
 {
    let (store, in_ops, item) = a_store_that_shows_an_item_after_its_targets_were_read(true).await;
    let ready = serde_json::to_string(
        &in_ops
            .ready_page_views(meerkat_workgraph::ReadyWorkFilter::default())
            .await
            .expect("the ready list"),
    )
    .expect("the ready list as text");
    item_was_shown(&store, &in_ops, &item, "the ready view", true).await;
    nothing_held_hidden_is_answered("the ready view", true, &ready);
}

/// The snapshot view, which reads an observation of the namespace.
#[tokio::test]
async fn an_item_shown_after_its_targets_were_read_is_not_answered_with_what_it_held_hidden_on_snapshot()
 {
    let (store, in_ops, item) = a_store_that_shows_an_item_after_its_targets_were_read(true).await;
    let snapshot = serde_json::to_string(
        &in_ops
            .snapshot_views(meerkat_workgraph::WorkGraphSnapshotFilter::default())
            .await
            .expect("the snapshot"),
    )
    .expect("the snapshot as text");
    item_was_shown(&store, &in_ops, &item, "the snapshot view", true).await;
    nothing_held_hidden_is_answered("the snapshot view", true, &snapshot);
}

// A READER THAT IS JUDGED BY ID IS JUDGED BEFORE ITS READ AND AFTER IT. The
// get of an item with no audience of its own (it takes its parents') and
// the readers of an item its caller holds (item_targets, item_view,
// item_views, and through them a write's whole answer) have no value to
// judge that carries the audience: the store decides from the item's id.
// Decided only after the read, an item rewritten and then shown inside that
// window is answered as it was read while hidden. Decided before the read
// as well, it is not: what is answered was read between two decisions that
// both give the item. The rows below are one for each shape and one for
// each judgment, on a store that reads at once and on one that does not.

/// An item in "ops" with a target, in the memory store, with the host that
/// made it and "ops".
async fn an_item_in_ops_with_a_target() -> (
    Arc<dyn WorkGraphStore>,
    WorkGraphService,
    WorkItem,
    WorkAudience,
) {
    let ops = WorkAudience::new("ops").expect("an audience name");
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), ops.clone()]));
    let made = host
        .create_with_audience(request(PUBLIC_TITLE), ops.clone())
        .await
        .expect("the item, in ops");
    let with_a_target: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": made.id,
        "expected_revision": made.revision,
        "description": "has a finish-by target",
    }))
    .expect("an update request");
    let (item, _) = host
        .update_with_targets(with_a_target, set_finish_by(PUBLIC_FINISH))
        .await
        .expect("the item's target")
        .into_parts();
    (rows, host, item, ops)
}

/// A reader in `audience` over `store`.
fn a_reader_in(
    store: &Arc<HiddenBeforeTheTargetsAreReadApart>,
    audience: WorkAudience,
) -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::clone(store) as Arc<dyn WorkGraphStore>,
        REALM,
        WorkNamespace::default(),
    )
    .with_audience_grant(WorkGraphAudienceGrant::member_of([audience]))
}

/// The scene of the row below: a parent in "finance" and under it a child
/// with no audience of its own, with a description and a target written
/// there, and a reader in "ops", which is given neither. The first time the
/// store answers one item with its targets, and after that read has its
/// answer, the host rewrites the child, gives it another target and moves
/// the parent into "ops".
async fn a_store_that_shows_a_child_through_its_parent_after_it_was_read(
    reads_at_once: bool,
) -> (
    Arc<HiddenBeforeTheTargetsAreReadApart>,
    WorkGraphService,
    WorkItem,
) {
    let ops = WorkAudience::new("ops").expect("an audience name");
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), ops.clone()]));
    let parent = host
        .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
        .await
        .expect("the parent, in finance");
    let made = host.create(request(CHILD_TITLE)).await.expect("the child");
    host.link(LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Parent,
        from_id: made.id.clone(),
        to_id: parent.id.clone(),
    })
    .await
    .expect("the child's parent edge");
    let linked = host
        .get(None, None, made.id.clone())
        .await
        .expect("the child, under its parent");
    let written_hidden: UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": linked.id,
        "expected_revision": linked.revision,
        "description": HIDDEN_DESCRIPTION,
    }))
    .expect("an update request");
    let (child, _) = host
        .update_with_targets(written_hidden, set_finish_by(HIDDEN_FINISH))
        .await
        .expect("the child's target")
        .into_parts();
    assert_eq!(child.audience().expect("its audience"), None);
    let parent = host
        .get(None, None, parent.id.clone())
        .await
        .expect("the parent, as it stands");
    let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(
        rows,
        reads_at_once,
        true,
    ));
    *store.after_item.lock().await = Some((host, child.clone(), parent, ops.clone()));
    let in_ops = a_reader_in(&store, ops);
    (store, in_ops, child)
}

/// The get, judged before its read. A child with no audience of its own is
/// under a parent its reader is not given. Were it read and judged only
/// afterwards, the host's rewrite of the child and its move of the parent,
/// landing between the two, would have the child answered as it was read:
/// with the description and the target it held hidden. Judged before the
/// read, the child is refused with nothing read of it.
#[tokio::test]
async fn a_child_shown_through_its_parent_after_it_was_read_is_not_answered_as_it_was_hidden() {
    for reads_at_once in [true, false] {
        let what = format!("the get view of a child, reads at once {reads_at_once}");
        let (store, in_ops, child) =
            a_store_that_shows_a_child_through_its_parent_after_it_was_read(reads_at_once).await;
        let answered = in_ops.get_view(None, None, child.id.clone()).await;
        let answer = match &answered {
            Ok(view) => serde_json::to_string(view).expect("the view as text"),
            Err(error) => format!("{error:?}"),
        };
        nothing_held_hidden_is_answered(&what, true, &answer);
        if store.after_item.lock().await.is_some() {
            assert!(
                answered.is_err(),
                "{what}: answered an item its store did not read: {answer}"
            );
        } else {
            let shown = serde_json::to_string(
                &in_ops
                    .get_view(None, None, child.id.clone())
                    .await
                    .expect("the child, shown to its reader"),
            )
            .expect("the view as text");
            assert!(
                shown.contains(PUBLIC_FINISH) && shown.contains(SHOWN_DESCRIPTION),
                "{what}: {shown}"
            );
        }
    }
}

/// The get, judged on what it read. The item is in its reader's audience
/// when the get judges it before its read; the host hides it, and gives it
/// another target, before the store reads it. The item the store answers
/// is judged by its own audience, and where the store reads its targets
/// apart the store decides again after them: it is not answered.
#[tokio::test]
async fn an_item_hidden_after_it_was_judged_and_before_it_was_read_is_not_answered() {
    for reads_at_once in [true, false] {
        let (rows, host, item, ops) = an_item_in_ops_with_a_target().await;
        let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(
            rows,
            reads_at_once,
            true,
        ));
        *store.before_item.lock().await = Some((host, item.clone(), audience()));
        let in_ops = a_reader_in(&store, ops);
        let answer = match in_ops.get_view(None, None, item.id.clone()).await {
            Ok(view) => serde_json::to_string(&view).expect("the view as text"),
            Err(error) => format!("{error:?}"),
        };
        assert!(
            store.before_item.lock().await.is_none(),
            "reads at once {reads_at_once}: the item was not hidden before the store read it"
        );
        assert!(
            !answer.contains(HIDDEN_FINISH) && !answer.contains("hidden, and given another"),
            "reads at once {reads_at_once}: the get view answered an item hidden before the \
             store read it: {answer}"
        );
    }
}

/// A reader of an item its caller holds, judged before its read. The value
/// is of an item its reader is not given, with a target written there. The
/// targets are read; then the host gives the item another target and moves
/// it into the reader's audience. Judged only after that read, the reader
/// would be answered the target the item held hidden. The target answered
/// is one read between two decisions that both give the item. The host's
/// change lands after the first read of the targets, and in a second scene
/// after the second: there the first decision does not give the item and
/// nothing more is read of it.
#[tokio::test]
async fn an_item_value_shown_after_its_targets_were_read_is_answered_no_target_it_held_hidden() {
    for (reads_at_once, after_read) in [(true, 1), (false, 1), (true, 2), (false, 2)] {
        let what = format!("reads at once {reads_at_once}, shown after read {after_read}");
        let (store, in_ops, item) =
            a_store_of_a_kind_that_shows_an_item_after_its_targets_were_read(reads_at_once, true)
                .await;
        store
            .after_at
            .store(after_read, std::sync::atomic::Ordering::SeqCst);
        let view = in_ops
            .item_view(item.clone())
            .await
            .expect("the view of an item the caller holds");
        assert_ne!(
            view.targets,
            finish_by(HIDDEN_FINISH),
            "{what}: an item value shown after its targets were read is answered the target \
             it held while its reader was not given it"
        );
        if after_read == 1 {
            assert!(
                store.after.lock().await.is_none(),
                "{what}: the item was not shown after its targets were read"
            );
            let views = in_ops
                .item_views(vec![item.clone()])
                .await
                .expect("the views of items the caller holds");
            assert_eq!(
                views
                    .iter()
                    .map(|view| view.targets.clone())
                    .collect::<Vec<_>>(),
                vec![finish_by(PUBLIC_FINISH)],
                "{what}"
            );
        }
    }
}

/// A reader of an item its caller holds, judged after its read. The item is
/// in its reader's audience at the first decision; the host hides it, and
/// gives it another target, before the read that is answered. The decision
/// after that read does not give the item, and no target is answered.
#[tokio::test]
async fn an_item_value_hidden_between_the_two_judgments_of_its_targets_is_answered_no_target() {
    for reads_at_once in [true, false] {
        let (rows, host, item, ops) = an_item_in_ops_with_a_target().await;
        let mut store = HiddenBeforeTheTargetsAreReadApart::over(rows, reads_at_once, true);
        store.then_at = 2;
        let store = Arc::new(store);
        *store.then.lock().await = Some((host, item.clone(), audience()));
        let in_ops = a_reader_in(&store, ops);
        let view = in_ops
            .item_view(item.clone())
            .await
            .expect("the view of an item the caller holds");
        assert!(
            store.then.lock().await.is_none(),
            "reads at once {reads_at_once}: the item was not hidden before the read of its \
             targets that is answered"
        );
        assert_eq!(
            view.targets,
            meerkat_workgraph::WorkItemTargets::none(),
            "reads at once {reads_at_once}: an item hidden between the two decisions is \
             answered a target"
        );
    }
}

/// THE STATUS OF A GOAL HIDDEN DURING ITS READ ANSWERS AS ITS BINDING DOES.
/// The status reads the binding, judges it by its item, and then reads the
/// item. A goal hidden between the two is not given at the second, and the
/// answer is the binding's own "names nothing", the one a goal the reader
/// was never given has: not the item's, which would say by its shape that
/// the binding was read.
#[tokio::test]
async fn a_goal_hidden_during_its_status_read_answers_as_a_binding_that_names_nothing() {
    let ops = WorkAudience::new("ops").expect("an audience name");
    let rows = an_opted_in_memory_store().await;
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([audience(), ops.clone()]));
    let goal = host
        .create_goal_with_targets(
            serde_json::from_value(json!({
                "title": "ship the quarter's plan",
                "target": {
                    "kind": "session",
                    "session_id": "019e63c2-0000-7000-8000-0000000000b9",
                },
                "mode": "review",
                "completion_policy": { "kind": "self_attest" },
                "delegated_authority": "add_evidence",
                "projection_policy": { "max_text_chars": 4096 },
            }))
            .expect("a goal request"),
            finish_by(PUBLIC_FINISH),
        )
        .await
        .expect("the goal");
    let item = host
        .set_audience(
            None,
            None,
            goal.item.item.id.clone(),
            goal.item.item.revision,
            Some(ops.clone()),
        )
        .await
        .expect("the goal in ops");
    let store = Arc::new(HiddenBeforeTheTargetsAreReadApart::over(rows, false, true));
    *store.then.lock().await = Some((host, item, audience()));
    let in_ops = a_reader_in(&store, ops);
    let status = || {
        serde_json::from_value::<meerkat_workgraph::GoalStatusRequest>(
            json!({ "binding_id": goal.attention.binding_id }),
        )
        .expect("a status request")
    };
    let during = in_ops
        .goal_status_view(status())
        .await
        .expect_err("the status of a goal hidden during its read");
    assert!(
        store.then.lock().await.is_none(),
        "the goal was not hidden during the read of its status"
    );
    let after = in_ops
        .goal_status_view(status())
        .await
        .expect_err("the status of a goal the reader is not given");
    assert_eq!(format!("{during:?}"), format!("{after:?}"));
    assert!(!format!("{during:?}").contains(HIDDEN_FINISH), "{during:?}");
}

on_both_stores!(
    a_keyed_create_with_a_target_answers_nothing_of_an_item_the_caller_is_not_given,
    a_keyed_create_with_a_target_answers_nothing_of_an_item_the_caller_is_not_given_in_the_sqlite_store,
    a_keyed_create_with_a_target_answers_nothing_of_an_item_the_caller_is_not_given_rows
);
on_both_stores!(
    an_item_value_a_caller_hands_in_is_answered_no_target_of_an_item_it_is_not_given,
    an_item_value_a_caller_hands_in_is_answered_no_target_of_an_item_it_is_not_given_in_the_sqlite_store,
    an_item_value_a_caller_hands_in_is_answered_no_target_of_an_item_it_is_not_given_rows
);
on_both_stores!(
    a_reader_outside_an_audience_is_answered_no_target_of_its_items,
    a_reader_outside_an_audience_is_answered_no_target_of_its_items_in_the_sqlite_store,
    a_reader_outside_an_audience_is_answered_no_target_of_its_items_rows
);

/// The timer of a host that arms every deadline and does nothing else: a
/// wait is opened through the tool only where a host has lent one.
struct ArmingTimer;

#[async_trait::async_trait]
impl meerkat_workgraph::WorkWaitTimer for ArmingTimer {
    async fn arm(
        &self,
        request: &meerkat_workgraph::WorkWaitTimerRequest,
    ) -> Result<meerkat_workgraph::WorkWaitTimerArmed, meerkat_workgraph::WorkWaitTimerError> {
        Ok(meerkat_workgraph::WorkWaitTimerArmed::new(
            format!("deadline-of-{}", request.wait_id),
            meerkat_workgraph::WorkWaitWakeDelivery::OwedOnly,
            Vec::new(),
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// `store` as a host serves it: with the host's timer installed.
fn with_a_wait_timer<S: WorkGraphStore + 'static>(store: S) -> Arc<dyn WorkGraphStore> {
    store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(Arc::new(ArmingTimer));
    Arc::new(store)
}

const WAIT: &str = "workgraph_wait";
const WAIT_STATUS: &str = "workgraph_wait_status";
const WAIT_THAT_NAMES_NOTHING: &str = "wait_that_names_nothing";

/// The waiter of the waits below, as a host binds it for its caller.
fn the_waiter() -> Value {
    json!({ "kind": "session", "session_id": SESSION_OUTSIDE })
}

fn a_wait_on(id: &str) -> Value {
    json!({
        "id": id,
        "until": "closed",
        "deadline_at": chrono::Utc::now() + chrono::Duration::hours(1),
        "waiter": the_waiter(),
    })
}

/// A WAIT IS OPENED ONLY ON AN ITEM ITS CALLER IS GIVEN, AND IS READ ONLY
/// WHILE ITS ITEM IS GIVEN. A wait names an item and says when it closed.
/// The reader outside the audience asks for a wait on the confidential
/// item, on its child and on a confidential item that is closed: each
/// answer is the answer the same call gets for a made-up id (for the closed
/// one too, which the host is told is closed), and no wait is recorded.
/// The same reader then opens a wait on the public item and reads it. The
/// host moves that item into the audience: read by its id, the wait now
/// answers as a wait id that names nothing, and the reader's list holds no
/// wait and says that none was left out. A member of the audience and the
/// host still read it.
async fn a_wait_is_opened_and_read_only_on_an_item_its_caller_is_given_rows(scene: Scene) {
    let absent = refused(&scene.outside, WAIT, a_wait_on(ABSENT)).await;
    let closed = scene
        .host
        .create_with_audience(request("closed, and confidential"), audience())
        .await
        .expect("a second confidential item");
    call(
        &scene.host,
        "workgraph_close",
        json!({ "id": closed.id, "expected_revision": closed.revision, "status": "cancelled" }),
    )
    .await;
    for hidden in [&scene.confidential, &scene.child, &closed] {
        let id = hidden.id.to_string();
        let answer = refused(&scene.outside, WAIT, a_wait_on(&id)).await;
        assert_eq!(
            spelled_absent(&answer, &id),
            format!("{absent:?}"),
            "a wait on {id}, which its caller is not given"
        );
    }
    let told = refused(&scene.host, WAIT, a_wait_on(&closed.id.to_string())).await;
    assert_ne!(
        spelled_absent(&told, &closed.id.to_string()),
        format!("{absent:?}"),
        "the host is told that the closed item is closed"
    );
    let everyones = json!({ "waiter": the_waiter() });
    assert_eq!(
        call(&scene.host, WAIT_STATUS, everyones.clone()).await["waits"],
        json!([]),
        "a refused wait was recorded"
    );

    let public = scene.public.id.to_string();
    let opened = call(&scene.outside, WAIT, a_wait_on(&public)).await;
    let wait_id = opened["wait"]["wait_id"]
        .as_str()
        .expect("the wait's id")
        .to_string();
    let by_id = json!({ "waiter": the_waiter(), "wait_id": wait_id });
    let given = call(&scene.outside, WAIT_STATUS, by_id.clone()).await;
    assert_eq!(given["waits"].as_array().map(Vec::len), Some(1), "{given}");
    assert_eq!(given["waits"][0]["item_id"], json!(public), "{given}");
    assert_eq!(
        call(&scene.outside, WAIT_STATUS, everyones.clone()).await["waits"],
        given["waits"],
        "the reader's list holds the wait on an item it is given"
    );

    let now = scene
        .host
        .get(None, None, scene.public.id.clone())
        .await
        .expect("the public item, as it stands");
    scene
        .host
        .set_audience(None, None, now.id.clone(), now.revision, Some(audience()))
        .await
        .expect("the public item, moved into the audience");
    let unknown = refused(
        &scene.outside,
        WAIT_STATUS,
        json!({ "waiter": the_waiter(), "wait_id": WAIT_THAT_NAMES_NOTHING }),
    )
    .await;
    let hidden = refused(&scene.outside, WAIT_STATUS, by_id.clone()).await;
    assert_eq!(
        format!("{hidden:?}").replace(&wait_id, WAIT_THAT_NAMES_NOTHING),
        format!("{unknown:?}"),
        "a wait whose item its reader is no longer given answers as a wait id that names nothing"
    );
    assert_eq!(
        call(&scene.outside, WAIT_STATUS, everyones.clone()).await,
        json!({ "waits": [], "truncated": false }),
        "the reader's list holds a wait of an item it is not given, or says one was left out"
    );
    assert_eq!(
        call(&scene.inside, WAIT_STATUS, by_id).await["waits"],
        given["waits"],
        "a member of the audience reads the wait"
    );
    assert_eq!(
        call(&scene.host, WAIT_STATUS, everyones).await["waits"],
        given["waits"],
        "the host reads the wait"
    );
}

#[tokio::test]
async fn a_wait_is_opened_and_read_only_on_an_item_its_caller_is_given() {
    let memory = MemoryWorkGraphStore::new();
    memory
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let store = with_a_wait_timer(memory);
    a_wait_is_opened_and_read_only_on_an_item_its_caller_is_given_rows(scene_in(store).await).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_wait_is_opened_and_read_only_on_an_item_its_caller_is_given_in_the_sqlite_store() {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = with_a_wait_timer(an_opted_in_sqlite_store(&dir).await);
    a_wait_is_opened_and_read_only_on_an_item_its_caller_is_given_rows(scene_in(store).await).await;
}

/// The host's membership source of the wake rows: one member and one
/// session are in "finance", one member and one session the host cannot
/// answer for, and every other caller is in no audience. It counts what it
/// is asked.
#[derive(Default)]
struct WakeMembership {
    asked: std::sync::atomic::AtomicUsize,
}

const MEMBER_OUTSIDE: &str = "ops/courier";
const MEMBER_HOLDING_THE_ITEM: &str = "ops/holder";

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for WakeMembership {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match caller.id.as_str() {
            MEMBER_IN_FINANCE | SESSION_INSIDE => {
                Ok(WorkGraphAudienceGrant::member_of([audience()]))
            }
            CALLER_THE_HOST_CANNOT_ANSWER_FOR | SESSION_THE_HOST_CANNOT_ANSWER_FOR => Err(
                WorkGraphError::Store("the host's membership source is not readable".to_string()),
            ),
            _ => Ok(WorkGraphAudienceGrant::outside_every_audience()),
        }
    }
}

fn a_member_waiter(id: &str) -> Value {
    json!({ "kind": "owner", "owner_key": { "kind": "agent", "id": id } })
}

fn a_session_waiter(id: &str) -> Value {
    json!({ "kind": "session", "session_id": id })
}

/// A wait for the close of `item`, opened by the host for `waiter`, with a
/// deadline an hour from now.
async fn a_wait_for(host: &WorkGraphService, item: &WorkItemId, waiter: Value) {
    let request: meerkat_workgraph::OpenWorkWaitRequest = serde_json::from_value(json!({
        "id": item,
        "until": "closed",
        "deadline_at": chrono::Utc::now() + chrono::Duration::hours(1),
        "waiter": waiter,
    }))
    .expect("a wait request");
    host.open_wait(request).await.expect("the wait");
}

/// The reason of every wake `waits` hands out for `item`, by its recipient
/// as the wake spells it.
async fn wake_reasons_of(
    waits: &meerkat_workgraph::WorkWaitHost,
    item: &WorkItemId,
) -> std::collections::BTreeMap<String, meerkat_workgraph::WorkWaitWakeReason> {
    let page = waits.owed_wakes(None, 64).await.expect("the owed wakes");
    assert!(page.unreadable.is_empty(), "{:?}", page.unreadable);
    page.wakes
        .iter()
        .filter(|owed| &owed.wake.item_id == item)
        .map(|owed| {
            (
                // Through a `Value`, so that the key reads as `told` spells
                // a recipient.
                serde_json::to_value(&owed.wake.recipient)
                    .expect("a recipient")
                    .to_string(),
                owed.wake.reason,
            )
        })
        .collect()
}

fn told(
    reasons: &std::collections::BTreeMap<String, meerkat_workgraph::WorkWaitWakeReason>,
    recipient: Value,
) -> meerkat_workgraph::WorkWaitWakeReason {
    let key = recipient.to_string();
    *reasons
        .get(&key)
        .unwrap_or_else(|| panic!("no wake for {key} among {reasons:?}"))
}

fn waiter_recipient(target: Value) -> Value {
    json!({ "kind": "waiter", "target": target })
}

/// Two callers may read the same item. Only the one the host selected
/// should receive its completion wake, even when the other is eligible.
/// Switching the recipient on a second item must leave both grants intact.
async fn recipients_are_selected_independently_of_read_access_rows(scene: Scene) {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let host = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(WakeMembership::default()));
    let waits = WorkWaitHost::new(Arc::clone(scene.host.store())).judging_recipients_as(&host);
    let analyst = host.for_caller(member(MEMBER_IN_FINANCE)).await.unwrap();
    let session = host
        .for_caller(WorkOwnerKey::session(SESSION_INSIDE).unwrap())
        .await
        .unwrap();
    let outsider = host.for_caller(member(MEMBER_OUTSIDE)).await.unwrap();
    for target in [
        a_member_waiter(MEMBER_IN_FINANCE),
        a_session_waiter(SESSION_INSIDE),
    ] {
        let item = scene
            .host
            .create_with_audience(request(CONFIDENTIAL_TITLE), audience())
            .await
            .unwrap();
        a_wait_for(&scene.host, &item.id, target.clone()).await;
        call(
            &scene.host,
            "workgraph_close",
            json!({
                "id": item.id, "expected_revision": item.revision, "status": "cancelled"
            }),
        )
        .await;
        scene
            .host
            .observe_waiting_waits(None, None, chrono::Utc::now(), 64)
            .await
            .unwrap();
        let owed = wake_reasons_of(&waits, &item.id).await;
        assert_eq!(owed.len(), 1);
        assert_eq!(
            told(&owed, waiter_recipient(target)),
            WorkWaitWakeReason::ConditionMet
        );
        for reader in [&analyst, &session] {
            assert_eq!(
                reader.get(None, None, item.id.clone()).await.unwrap().title,
                CONFIDENTIAL_TITLE
            );
        }
        assert!(
            !ids_of(&call(&outsider, "workgraph_list", json!({})).await["items"])
                .contains(&item.id.as_str().to_owned())
        );
    }
}

on_both_stores!(
    recipients_are_selected_independently_of_read_access,
    recipients_are_selected_independently_of_read_access_in_sqlite,
    recipients_are_selected_independently_of_read_access_rows
);

/// A WAKE TELLS A RECIPIENT THAT IS NO LONGER GIVEN ITS ITEM ONLY THAT THE
/// WAIT ENDED. The host opens waits on an item everybody is given: for a
/// member and a session outside every audience, for a member and a session
/// in "finance", and for a member and a session its membership source
/// cannot answer for. It then moves the item into "finance" and closes it,
/// which ends every wait as satisfied. The wakes the store owes, read by a
/// handle that judges recipients by the host's source: the two recipients
/// in "finance" are told that the condition was met; the four others are
/// told `item_not_readable`, and their wait's own record still says that
/// it was satisfied. Read by a handle with no source, every recipient
/// belongs to no audience and all six are told `item_not_readable`. The
/// host then clears the item's audience: the same six wakes, read again,
/// all say that the condition was met, because the reason is decided at
/// each read and stored nowhere.
async fn a_wake_tells_a_recipient_not_given_its_item_only_that_the_wait_ended_rows(scene: Scene) {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let store = Arc::clone(scene.host.store());
    let source = Arc::new(WakeMembership::default());
    let sourced = scene
        .host
        .clone()
        .with_audience_membership(Arc::clone(&source) as Arc<dyn WorkGraphAudienceMembership>);
    let judged = WorkWaitHost::new(Arc::clone(&store)).judging_recipients_as(&sourced);
    let unjudged = WorkWaitHost::new(Arc::clone(&store));

    let item = scene
        .host
        .create(request("a report everybody waits for"))
        .await
        .expect("the waited item");
    let waiters = [
        a_member_waiter(MEMBER_OUTSIDE),
        a_session_waiter(SESSION_OUTSIDE),
        a_member_waiter(MEMBER_IN_FINANCE),
        a_session_waiter(SESSION_INSIDE),
        a_member_waiter(CALLER_THE_HOST_CANNOT_ANSWER_FOR),
        a_session_waiter(SESSION_THE_HOST_CANNOT_ANSWER_FOR),
    ];
    for waiter in &waiters {
        a_wait_for(&scene.host, &item.id, waiter.clone()).await;
    }
    assert!(
        wake_reasons_of(&judged, &item.id).await.is_empty(),
        "a wait that has not ended owes no wake"
    );

    let moved = scene
        .host
        .set_audience(None, None, item.id.clone(), item.revision, Some(audience()))
        .await
        .expect("the item, moved into the audience");
    call(
        &scene.host,
        "workgraph_close",
        json!({ "id": moved.id, "expected_revision": moved.revision, "status": "cancelled" }),
    )
    .await;
    scene
        .host
        .observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let reasons = wake_reasons_of(&judged, &item.id).await;
    assert_eq!(reasons.len(), waiters.len(), "{reasons:?}");
    for inside in [
        a_member_waiter(MEMBER_IN_FINANCE),
        a_session_waiter(SESSION_INSIDE),
    ] {
        assert_eq!(
            told(&reasons, waiter_recipient(inside.clone())),
            WorkWaitWakeReason::ConditionMet,
            "{inside} is in the item's audience"
        );
    }
    for outside in [
        a_member_waiter(MEMBER_OUTSIDE),
        a_session_waiter(SESSION_OUTSIDE),
        a_member_waiter(CALLER_THE_HOST_CANNOT_ANSWER_FOR),
        a_session_waiter(SESSION_THE_HOST_CANNOT_ANSWER_FOR),
    ] {
        assert_eq!(
            told(&reasons, waiter_recipient(outside.clone())),
            WorkWaitWakeReason::ItemNotReadable,
            "{outside} is not given the item as it stands"
        );
    }
    // The wait's own record is the machine's: every wait was satisfied.
    for waiter in &waiters {
        let waits = call(&scene.host, WAIT_STATUS, json!({ "waiter": waiter })).await;
        let of_the_item: Vec<&Value> = waits["waits"]
            .as_array()
            .expect("the waits")
            .iter()
            .filter(|wait| wait["item_id"] == json!(item.id))
            .collect();
        assert_eq!(of_the_item.len(), 1, "{waits}");
        assert_eq!(of_the_item[0]["state"], json!("satisfied"), "{waits}");
    }

    let with_no_source = wake_reasons_of(&unjudged, &item.id).await;
    assert_eq!(with_no_source.len(), waiters.len(), "{with_no_source:?}");
    assert!(
        with_no_source
            .values()
            .all(|reason| *reason == WorkWaitWakeReason::ItemNotReadable),
        "a handle with no source judges every recipient as in no audience: {with_no_source:?}"
    );

    let shown = scene
        .host
        .get(None, None, item.id.clone())
        .await
        .expect("the item, as it stands");
    scene
        .host
        .set_audience(None, None, shown.id.clone(), shown.revision, None)
        .await
        .expect("the item, with its audience cleared");
    for (who, waits) in [("judged", &judged), ("with no source", &unjudged)] {
        let again = wake_reasons_of(waits, &item.id).await;
        assert_eq!(again.len(), waiters.len(), "{who}: {again:?}");
        assert!(
            again
                .values()
                .all(|reason| *reason == WorkWaitWakeReason::ConditionMet),
            "{who}: a wake read again after the item lost its audience: {again:?}"
        );
    }
}

#[tokio::test]
async fn a_wake_tells_a_recipient_not_given_its_item_only_that_the_wait_ended() {
    a_wake_tells_a_recipient_not_given_its_item_only_that_the_wait_ended_rows(scene().await).await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_wake_tells_a_recipient_not_given_its_item_only_that_the_wait_ended_in_the_sqlite_store()
{
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = an_opted_in_sqlite_store(&dir).await;
    a_wake_tells_a_recipient_not_given_its_item_only_that_the_wait_ended_rows(
        scene_in(Arc::new(store)).await,
    )
    .await;
}

/// A WAKE JUDGED FOR A SECOND READER SAYS WHAT BOTH ARE GIVEN. A host that
/// delivers a wake to somebody the wait's record names by no key of its own
/// judges the wake once more for that reader. A member in "finance" and a
/// member in no audience each wait for the close of an item; the host moves
/// the item into "finance" and closes it. The store's handle hands the first
/// wake with its cause and the second with `item_not_readable`. Judged once
/// more: the first wake keeps its cause for a second reader in "finance" and
/// says `item_not_readable` for one outside it; the second wake stays
/// `item_not_readable` for either, because a second reading never gives
/// back what the first withheld. Nothing but the reason changes. A handle
/// with no membership source gives every second reader no audience. Once
/// the item has no audience, every reading gives the cause.
#[tokio::test]
async fn a_wake_judged_for_a_second_reader_says_what_both_are_given() {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let scene = scene().await;
    let store = Arc::clone(scene.host.store());
    let sourced = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(WakeMembership::default()));
    let judged = WorkWaitHost::new(Arc::clone(&store)).judging_recipients_as(&sourced);
    let unjudged = WorkWaitHost::new(Arc::clone(&store));

    let item = scene
        .host
        .create(request("a report two members wait for"))
        .await
        .expect("the waited item");
    for member in [MEMBER_IN_FINANCE, MEMBER_OUTSIDE] {
        a_wait_for(&scene.host, &item.id, a_member_waiter(member)).await;
    }
    let moved = scene
        .host
        .set_audience(None, None, item.id.clone(), item.revision, Some(audience()))
        .await
        .expect("the item, moved into the audience");
    call(
        &scene.host,
        "workgraph_close",
        json!({ "id": moved.id, "expected_revision": moved.revision, "status": "cancelled" }),
    )
    .await;
    scene
        .host
        .observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let handed = || async {
        let page = judged.owed_wakes(None, 64).await.expect("the owed wakes");
        let of = |member: &str| {
            let recipient = waiter_recipient(a_member_waiter(member));
            page.wakes
                .iter()
                .find(|owed| {
                    owed.wake.item_id == item.id
                        && serde_json::to_value(&owed.wake.recipient).expect("a recipient")
                            == recipient
                })
                .cloned()
                .unwrap_or_else(|| panic!("the wake of {member}: {:?}", page.wakes))
        };
        (of(MEMBER_IN_FINANCE), of(MEMBER_OUTSIDE))
    };
    let (of_the_member_inside, of_the_member_outside) = handed().await;
    assert_eq!(
        (
            of_the_member_inside.wake.reason,
            of_the_member_outside.wake.reason
        ),
        (
            WorkWaitWakeReason::ConditionMet,
            WorkWaitWakeReason::ItemNotReadable
        ),
        "the wakes as the store's handle hands them, each judged for its recorded recipient"
    );

    let reader = |member: &str| WorkOwnerKey::agent(member).expect("an agent key");
    let mut said = Vec::new();
    for (owed, second_reader) in [
        (&of_the_member_inside, MEMBER_IN_FINANCE),
        (&of_the_member_inside, MEMBER_OUTSIDE),
        (&of_the_member_outside, MEMBER_IN_FINANCE),
        (&of_the_member_outside, MEMBER_OUTSIDE),
    ] {
        let again = judged
            .owed_wake_as_also_given_to(owed, &reader(second_reader))
            .await;
        assert_eq!(
            (
                &again.wake.wake_key,
                &again.wake.wait_id,
                &again.wake.item_id,
                &again.wake.recipient,
                &again.realm_id,
                &again.namespace,
                again.deadline_at,
                again.ended_at,
            ),
            (
                &owed.wake.wake_key,
                &owed.wake.wait_id,
                &owed.wake.item_id,
                &owed.wake.recipient,
                &owed.realm_id,
                &owed.namespace,
                owed.deadline_at,
                owed.ended_at,
            ),
            "a second reading changes nothing but the reason"
        );
        said.push(again.wake.reason);
    }
    assert_eq!(
        said,
        [
            WorkWaitWakeReason::ConditionMet,
            WorkWaitWakeReason::ItemNotReadable,
            WorkWaitWakeReason::ItemNotReadable,
            WorkWaitWakeReason::ItemNotReadable,
        ],
        "the wake of the member in the audience, read also for a member in it and for one \
         outside it, then the wake of the member outside it, read also for the same two"
    );
    assert_eq!(
        unjudged
            .owed_wake_as_also_given_to(&of_the_member_inside, &reader(MEMBER_IN_FINANCE))
            .await
            .wake
            .reason,
        WorkWaitWakeReason::ItemNotReadable,
        "a handle with no membership source gives a second reader no audience"
    );

    let shown = scene
        .host
        .get(None, None, item.id.clone())
        .await
        .expect("the item, as it stands");
    scene
        .host
        .set_audience(None, None, shown.id.clone(), shown.revision, None)
        .await
        .expect("the item, with its audience cleared");
    let (of_the_member_inside, of_the_member_outside) = handed().await;
    for (owed, second_reader) in [
        (&of_the_member_inside, MEMBER_OUTSIDE),
        (&of_the_member_outside, MEMBER_IN_FINANCE),
    ] {
        assert_eq!(
            judged
                .owed_wake_as_also_given_to(owed, &reader(second_reader))
                .await
                .wake
                .reason,
            WorkWaitWakeReason::ConditionMet,
            "an item with no audience is given to every reader"
        );
    }
}

/// AN OWNER JUDGED ALONE IS GIVEN THE ITEM OF AN OWED WAKE, OR IS NOT. What
/// a wake's recorded recipient and a second reader are both given does not
/// say which of the two is not given the item once the wake was withheld.
/// `owed_wake_item_is_given_to` answers for one owner alone. A member in
/// "finance" and a member in no audience each wait for the close of an
/// item; the host moves the item into "finance" and closes it. Of either
/// wake, the member in "finance" is given the item and the member outside
/// it is not, whatever the wake's own recipient was given. A handle with no
/// membership source gives no owner an audience. Once the item has no
/// audience, every owner is given it.
#[tokio::test]
async fn an_owner_judged_alone_is_given_the_item_of_an_owed_wake_or_is_not() {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let scene = scene().await;
    let store = Arc::clone(scene.host.store());
    let sourced = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(WakeMembership::default()));
    let judged = WorkWaitHost::new(Arc::clone(&store)).judging_recipients_as(&sourced);
    let unjudged = WorkWaitHost::new(Arc::clone(&store));

    let item = scene
        .host
        .create(request("a report two members wait for"))
        .await
        .expect("the waited item");
    for member in [MEMBER_IN_FINANCE, MEMBER_OUTSIDE] {
        a_wait_for(&scene.host, &item.id, a_member_waiter(member)).await;
    }
    let moved = scene
        .host
        .set_audience(None, None, item.id.clone(), item.revision, Some(audience()))
        .await
        .expect("the item, moved into the audience");
    call(
        &scene.host,
        "workgraph_close",
        json!({ "id": moved.id, "expected_revision": moved.revision, "status": "cancelled" }),
    )
    .await;
    scene
        .host
        .observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let page = judged.owed_wakes(None, 64).await.expect("the owed wakes");
    let of = |member: &str| {
        let recipient = waiter_recipient(a_member_waiter(member));
        page.wakes
            .iter()
            .find(|owed| {
                owed.wake.item_id == item.id
                    && serde_json::to_value(&owed.wake.recipient).expect("a recipient") == recipient
            })
            .cloned()
            .unwrap_or_else(|| panic!("the wake of {member}: {:?}", page.wakes))
    };
    let (of_the_member_inside, of_the_member_outside) = (of(MEMBER_IN_FINANCE), of(MEMBER_OUTSIDE));
    assert_eq!(
        (
            of_the_member_inside.wake.reason,
            of_the_member_outside.wake.reason
        ),
        (
            WorkWaitWakeReason::ConditionMet,
            WorkWaitWakeReason::ItemNotReadable
        ),
        "the wakes as the store's handle hands them, each judged for its recorded recipient"
    );

    let owner = |member: &str| WorkOwnerKey::agent(member).expect("an agent key");
    let mut given = Vec::new();
    for (owed, alone) in [
        (&of_the_member_inside, MEMBER_IN_FINANCE),
        (&of_the_member_inside, MEMBER_OUTSIDE),
        (&of_the_member_outside, MEMBER_IN_FINANCE),
        (&of_the_member_outside, MEMBER_OUTSIDE),
    ] {
        given.push(judged.owed_wake_item_is_given_to(owed, &owner(alone)).await);
    }
    assert_eq!(
        given,
        [true, false, true, false],
        "of the wake of the member in the audience, then of the wake of the member outside it: \
         whether a member in the audience and a member outside it, each judged alone, is given \
         the item"
    );
    assert!(
        !unjudged
            .owed_wake_item_is_given_to(&of_the_member_outside, &owner(MEMBER_IN_FINANCE))
            .await,
        "a handle with no membership source gives no owner an audience"
    );

    let shown = scene
        .host
        .get(None, None, item.id.clone())
        .await
        .expect("the item, as it stands");
    scene
        .host
        .set_audience(None, None, shown.id.clone(), shown.revision, None)
        .await
        .expect("the item, with its audience cleared");
    for alone in [MEMBER_IN_FINANCE, MEMBER_OUTSIDE] {
        assert!(
            judged
                .owed_wake_item_is_given_to(&of_the_member_outside, &owner(alone))
                .await,
            "an item with no audience is given to every owner"
        );
    }
    assert!(
        unjudged
            .owed_wake_item_is_given_to(&of_the_member_outside, &owner(MEMBER_OUTSIDE))
            .await,
        "and so it is by a handle with no membership source"
    );
}

/// THE OWNER'S WAKE IS JUDGED AS THE WAITER'S IS. A member claims an item
/// everybody is given and another member waits for its close. The host
/// moves the item into "finance", where neither of them is, and the wait's
/// deadline passes with the item still open: the wait owes its waiter and
/// the item's owner one wake each, and both are told `item_not_readable`.
/// A second item is claimed and waited for in the same way and keeps no
/// audience: both of its wakes say that the deadline passed.
async fn the_owners_wake_is_judged_as_the_waiters_is_rows(scene: Scene) {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let store = Arc::clone(scene.host.store());
    let sourced = scene
        .host
        .clone()
        .with_audience_membership(Arc::new(WakeMembership::default()));
    let judged = WorkWaitHost::new(Arc::clone(&store)).judging_recipients_as(&sourced);
    let holder = json!({ "kind": "agent", "id": MEMBER_HOLDING_THE_ITEM });

    let mut items = Vec::new();
    for title in ["held, then confidential", "held, and public"] {
        let created = scene
            .host
            .create(request(title))
            .await
            .expect("an item to hold");
        let claimed = call(
            &scene.host,
            "workgraph_claim",
            json!({
                "id": created.id,
                "expected_revision": created.revision,
                "owner": { "key": holder },
            }),
        )
        .await;
        let claimed: WorkItem =
            serde_json::from_value(claimed["item"].clone()).expect("the claimed item");
        a_wait_for(&scene.host, &claimed.id, a_member_waiter(MEMBER_OUTSIDE)).await;
        items.push(claimed);
    }
    scene
        .host
        .set_audience(
            None,
            None,
            items[0].id.clone(),
            items[0].revision,
            Some(audience()),
        )
        .await
        .expect("the first item, moved into the audience");
    let sweep = judged
        .observe_due(chrono::Utc::now() + chrono::Duration::hours(2), 64)
        .await
        .expect("the sweep past the deadlines");
    assert!(sweep.failures.is_empty(), "{:?}", sweep.failures);

    let recipients = [
        waiter_recipient(a_member_waiter(MEMBER_OUTSIDE)),
        json!({ "kind": "owner", "owner_key": holder }),
    ];
    let hidden = wake_reasons_of(&judged, &items[0].id).await;
    let public = wake_reasons_of(&judged, &items[1].id).await;
    for recipient in recipients {
        assert_eq!(
            told(&hidden, recipient.clone()),
            WorkWaitWakeReason::ItemNotReadable,
            "{recipient} is not given the item that was moved into the audience"
        );
        assert_eq!(
            told(&public, recipient.clone()),
            WorkWaitWakeReason::DeadlinePassed,
            "{recipient} is given the item that has no audience"
        );
    }
}

on_both_stores!(
    the_owners_wake_is_judged_as_the_waiters_is,
    the_owners_wake_is_judged_as_the_waiters_is_in_the_sqlite_store,
    the_owners_wake_is_judged_as_the_waiters_is_rows
);

/// A STORE THAT KEEPS NO AUDIENCES HANDS EVERY WAKE WHOLE AND ASKS NOBODY.
/// On a memory store its host did not opt into named audiences no item has
/// an audience, so no recipient can be outside one: the wake carries the
/// machine's cause, and the host's membership source is not asked.
#[tokio::test]
async fn a_store_that_keeps_no_audiences_hands_every_wake_whole_and_asks_no_membership() {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    assert!(!store.keeps_audiences());
    let host = WorkGraphService::with_scope(Arc::clone(&store), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host());
    let source = Arc::new(WakeMembership::default());
    let sourced = host
        .clone()
        .with_audience_membership(Arc::clone(&source) as Arc<dyn WorkGraphAudienceMembership>);
    let judged = WorkWaitHost::new(Arc::clone(&store)).judging_recipients_as(&sourced);

    let item = host
        .create(request("a report on a store with no audiences"))
        .await
        .expect("the waited item");
    a_wait_for(&host, &item.id, a_member_waiter(MEMBER_OUTSIDE)).await;
    call(
        &host,
        "workgraph_close",
        json!({ "id": item.id, "expected_revision": item.revision, "status": "cancelled" }),
    )
    .await;
    host.observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let reasons = wake_reasons_of(&judged, &item.id).await;
    assert_eq!(
        told(&reasons, waiter_recipient(a_member_waiter(MEMBER_OUTSIDE))),
        WorkWaitWakeReason::ConditionMet
    );
    assert_eq!(
        source.asked.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the membership source was asked on a store that keeps no audiences"
    );
}

/// A store that holds its rows in another store, lists the waits that owe a
/// wake from there, and could not say whether it keeps audiences.
struct StoreThatCouldNotSay {
    rows: Arc<dyn WorkGraphStore>,
}

#[async_trait::async_trait]
impl WorkGraphStore for StoreThatCouldNotSay {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Custom
    }

    async fn get_store_time_utc(&self) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
        self.rows.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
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
        self.rows.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.rows.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: chrono::DateTime<chrono::Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.rows.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.rows.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.rows.list_events(filter).await
    }

    fn audience_keeping(&self) -> meerkat_workgraph::WorkGraphAudienceKeeping {
        meerkat_workgraph::WorkGraphAudienceKeeping::NotKnown
    }

    async fn list_waits_with_undelivered_wakes_store_wide(
        &self,
        after: Option<&meerkat_workgraph::WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<meerkat_workgraph::WorkWaitPage, WorkGraphError> {
        self.rows
            .list_waits_with_undelivered_wakes_store_wide(after, limit)
            .await
    }
}

/// A STORE THAT COULD NOT SAY WHETHER IT KEEPS AUDIENCES HANDS EVERY WAKE
/// REDUCED. The rows are those of the store above that keeps none: the
/// item has no audience and its waiter's wake is whole there. Read through
/// a store that answers "could not say" to the question, the same wake is
/// told `details_not_readable`: an answer that is not known is not taken for
/// "keeps none". The membership source is not asked.
#[tokio::test]
async fn a_store_that_could_not_say_whether_it_keeps_audiences_hands_every_wake_reduced() {
    use meerkat_workgraph::{WorkWaitHost, WorkWaitWakeReason};
    let rows: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host());
    let source = Arc::new(WakeMembership::default());
    let sourced = host
        .clone()
        .with_audience_membership(Arc::clone(&source) as Arc<dyn WorkGraphAudienceMembership>);

    let item = host
        .create(request("a report on a store that could not say"))
        .await
        .expect("the waited item");
    a_wait_for(&host, &item.id, a_member_waiter(MEMBER_OUTSIDE)).await;
    call(
        &host,
        "workgraph_close",
        json!({ "id": item.id, "expected_revision": item.revision, "status": "cancelled" }),
    )
    .await;
    host.observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let recipient = waiter_recipient(a_member_waiter(MEMBER_OUTSIDE));
    let said = WorkWaitHost::new(Arc::clone(&rows)).judging_recipients_as(&sourced);
    assert_eq!(
        told(&wake_reasons_of(&said, &item.id).await, recipient.clone()),
        WorkWaitWakeReason::ConditionMet,
        "the store that says it keeps none hands the wake whole"
    );
    let could_not_say: Arc<dyn WorkGraphStore> = Arc::new(StoreThatCouldNotSay { rows });
    let unsaid = WorkWaitHost::new(could_not_say).judging_recipients_as(&sourced);
    assert_eq!(
        told(&wake_reasons_of(&unsaid, &item.id).await, recipient),
        WorkWaitWakeReason::DetailsNotReadable,
        "the store that could not say hands the wake reduced"
    );
    assert_eq!(
        source.asked.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the membership source was asked for a store that could not say"
    );
}

/// WHAT CANNOT BE DECIDED IS DECIDED AGAINST AN OWNER JUDGED ALONE. The rows
/// are those of a store that keeps no audiences: the item has no audience,
/// and read through that store every owner is given it and nobody is asked.
/// Read through a store that could not say whether it keeps audiences, the
/// same owner is answered as not given the same item: an answer that is not
/// known is not taken for "keeps none". The membership source is not asked
/// by either.
#[tokio::test]
async fn an_owner_judged_alone_is_not_given_an_item_where_the_store_could_not_say() {
    use meerkat_workgraph::WorkWaitHost;
    let rows: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let host = WorkGraphService::with_scope(Arc::clone(&rows), REALM, WorkNamespace::default())
        .with_audience_grant(WorkGraphAudienceGrant::host());
    let source = Arc::new(WakeMembership::default());
    let sourced = host
        .clone()
        .with_audience_membership(Arc::clone(&source) as Arc<dyn WorkGraphAudienceMembership>);

    let item = host
        .create(request("a report on a store that could not say"))
        .await
        .expect("the waited item");
    a_wait_for(&host, &item.id, a_member_waiter(MEMBER_OUTSIDE)).await;
    call(
        &host,
        "workgraph_close",
        json!({ "id": item.id, "expected_revision": item.revision, "status": "cancelled" }),
    )
    .await;
    host.observe_waiting_waits(None, None, chrono::Utc::now(), 64)
        .await
        .expect("the waits, observed after the close");

    let said = WorkWaitHost::new(Arc::clone(&rows)).judging_recipients_as(&sourced);
    let page = said.owed_wakes(None, 64).await.expect("the owed wakes");
    let owed = page
        .wakes
        .iter()
        .find(|owed| owed.wake.item_id == item.id)
        .cloned()
        .unwrap_or_else(|| panic!("the wake of the item's wait: {:?}", page.wakes));
    let owner = WorkOwnerKey::agent(MEMBER_IN_FINANCE).expect("an agent key");
    assert!(
        said.owed_wake_item_is_given_to(&owed, &owner).await,
        "the store that says it keeps none gives every owner every item"
    );
    let could_not_say: Arc<dyn WorkGraphStore> = Arc::new(StoreThatCouldNotSay { rows });
    let unsaid = WorkWaitHost::new(could_not_say).judging_recipients_as(&sourced);
    assert!(
        !unsaid.owed_wake_item_is_given_to(&owed, &owner).await,
        "the store that could not say: the owner is taken as not given the item"
    );
    assert_eq!(
        source.asked.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the membership source was asked where no store judged a reader"
    );
}

/// The rows of the order both built-in stores commit their events in: an
/// event with a lower sequence is never committed after one with a higher
/// sequence. A reader that passes over the events it is not given relies on
/// it when it continues behind the newest sequence it read: once a sequence
/// was read as the ledger's newest, the events at or below it are those a
/// read made after it holds, and no other appears there later.
///
/// The memory store gives a sequence out and records its event under one
/// write guard. The SQLite store's sequence is given out by the insert
/// inside its write transaction, and one write transaction at a time holds
/// the file.
///
/// Writers create items at the same time while a reader takes samples: the
/// ledger's newest sequence, and then the sequences the ledger holds at or
/// below it. When the writers have ended, every sample is held against the
/// ledger as it stands: at or below the sampled sequence it holds what the
/// sample saw and nothing more. Answers how many samples were taken between
/// two writes (after the first event and before the last).
async fn no_event_is_committed_at_or_below_a_sequence_read_as_the_newest_rows(
    store: Arc<dyn WorkGraphStore>,
    writers: usize,
    writes_each: usize,
) -> usize {
    fn the_ledger() -> WorkGraphEventFilter {
        WorkGraphEventFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(WorkNamespace::default()),
            all_namespaces: false,
            after_seq: None,
            limit: None,
        }
    }

    async fn sequences(store: &Arc<dyn WorkGraphStore>) -> Vec<i64> {
        store
            .list_events(the_ledger())
            .await
            .expect("the ledger")
            .into_iter()
            .filter_map(|event| event.seq)
            .collect()
    }

    let writing: Vec<_> = (0..writers)
        .map(|writer| {
            let service =
                WorkGraphService::with_scope(Arc::clone(&store), REALM, WorkNamespace::default());
            tokio::spawn(async move {
                for write in 0..writes_each {
                    service
                        .create(request(&format!("writer {writer}, item {write}")))
                        .await
                        .expect("an item");
                    tokio::task::yield_now().await;
                }
            })
        })
        .collect();

    let mut samples = Vec::new();
    while !writing.iter().all(|writer| writer.is_finished()) {
        let newest = store
            .latest_event_seq(the_ledger())
            .await
            .expect("the ledger's newest sequence");
        let held: Vec<i64> = sequences(&store)
            .await
            .into_iter()
            .filter(|seq| Some(*seq) <= newest)
            .collect();
        samples.push((newest, held));
        tokio::task::yield_now().await;
    }
    for writer in writing {
        writer.await.expect("a writer");
    }

    let at_rest = sequences(&store).await;
    assert_eq!(
        at_rest.len(),
        writers * writes_each,
        "one event for each item created"
    );
    assert!(
        at_rest
            .iter()
            .zip(at_rest.iter().skip(1))
            .all(|(lower, higher)| lower < higher),
        "the ledger is read in the order of its sequences"
    );
    let mut between_two_writes = 0;
    for (newest, held) in samples {
        let held_at_rest: Vec<i64> = at_rest
            .iter()
            .copied()
            .filter(|seq| Some(*seq) <= newest)
            .collect();
        assert_eq!(
            held, held_at_rest,
            "an event was committed at or below {newest:?} after that sequence was read as the \
             ledger's newest"
        );
        if !held.is_empty() && held.len() < at_rest.len() {
            between_two_writes += 1;
        }
    }
    between_two_writes
}

/// On the memory store, with every task on one thread: each writer hands
/// the thread on after each item and the reader after each sample, so the
/// samples fall between the writes in every run, and the row says so.
#[tokio::test]
async fn no_event_is_committed_at_or_below_a_sequence_read_as_the_newest_in_the_memory_store() {
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let between_two_writes =
        no_event_is_committed_at_or_below_a_sequence_read_as_the_newest_rows(store, 4, 50).await;
    assert!(
        between_two_writes > 0,
        "the reader sampled the ledger between two writes"
    );
}

/// On the SQLite store, where every write and every read opens a connection
/// of its own: the writers' transactions run against each other and against
/// the reader's observations. How many samples fall between two writes
/// depends on the run; what is asserted of each does not.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_event_is_committed_at_or_below_a_sequence_read_as_the_newest_in_the_sqlite_store() {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let store = meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
        .expect("the store");
    no_event_is_committed_at_or_below_a_sequence_read_as_the_newest_rows(Arc::new(store), 4, 20)
        .await;
}
