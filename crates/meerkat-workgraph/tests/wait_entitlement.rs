//! What a caller who is not entitled to an item learns of it from a wait.
//!
//! Nothing: not that the item exists, not that it closed, not its entries
//! and not its evidence count. A service acts under one namespace grant (one
//! realm, one namespace). A wait opened on an item id that lives in another
//! namespace or realm is answered exactly as a wait on an id no item has,
//! and a status read by a wait id or an item id outside the grant is
//! answered as a read of an id nothing has. A call that names the other
//! namespace or realm itself is refused for the name, before any item is
//! looked at.
//!
//! A caller who is entitled to an item learns no more of its checklist than
//! the one number its own wait recorded: the receipt and the status row of a
//! wait on a checklist name no entry and no evidence record.

#![allow(clippy::expect_used, clippy::panic)]

#[macro_use]
mod wait_condition_support;

use std::sync::Arc;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    WorkGraphService, WorkGraphToolErrorCode, WorkItem, WorkNamespace, WorkStatus,
    handle_unscoped_workgraph_tools_call,
};
use serde_json::{Value, json};
use wait_condition_support::{Fixture, REALM, waiter};

over_both_stores!(
    an_open_on_an_item_outside_the_grant_answers_as_for_an_id_no_item_has,
    a_status_read_outside_the_grant_answers_as_for_an_id_nothing_has,
    a_checklist_waits_answers_name_no_entry_and_one_summed_count,
);

const OTHER_NAMESPACE: &str = "other-team";
const OTHER_REALM: &str = "other-realm";
const ABSENT_ITEM: &str = "work_no-item-has-this-id";

/// A service over the fixture's store under another grant.
fn granted(fx: &Fixture, realm: &str, namespace: &str) -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::clone(&fx.store),
        realm,
        WorkNamespace::new(namespace).expect("namespace"),
    )
}

/// Under `service`'s grant: a checklist with one entry that holds an
/// evidence record, and a second checklist that is closed.
async fn items_under(service: &WorkGraphService) -> (WorkItem, WorkItem, WorkItem) {
    let call = |tool: &'static str, arguments: Value| async move {
        handle_unscoped_workgraph_tools_call(service, tool, &arguments)
            .await
            .expect("a call under the other grant")
    };
    let item = |answer: Value| -> WorkItem {
        serde_json::from_value(answer["item"].clone()).expect("the item of an answer")
    };
    let parent = item(call("workgraph_create", json!({ "title": "their checklist" })).await);
    let entry = item(call("workgraph_create", json!({ "title": "their entry" })).await);
    call(
        "workgraph_link",
        json!({ "kind": "parent", "from_id": entry.id, "to_id": parent.id }),
    )
    .await;
    call(
        "workgraph_add_evidence",
        json!({
            "id": entry.id,
            "expected_revision": entry.revision,
            "evidence": { "kind": "note", "id": "their-evidence" },
        }),
    )
    .await;
    let closed = item(call("workgraph_create", json!({ "title": "their closed item" })).await);
    call(
        "workgraph_close",
        json!({
            "id": closed.id,
            "expected_revision": closed.revision,
            "status": "completed",
        }),
    )
    .await;
    let closed = service
        .get(None, None, closed.id.clone())
        .await
        .expect("their closed item");
    assert_eq!(closed.status, WorkStatus::Completed);
    (parent, entry, closed)
}

/// The refusal of one `workgraph_wait` call through `service`, as its kind
/// and its words with the item id the caller gave taken out.
async fn refusal_of_open(
    service: &WorkGraphService,
    id: &str,
    until: &str,
    on: Option<&str>,
    scope: &Value,
) -> (WorkGraphToolErrorCode, String) {
    let mut arguments = json!({
        "id": id,
        "until": until,
        "deadline_at": Utc::now() + Duration::hours(1),
        "waiter": waiter(),
    });
    if let Some(on) = on {
        arguments["on"] = json!(on);
    }
    for (name, value) in scope.as_object().expect("scope members") {
        arguments[name] = value.clone();
    }
    let refused = handle_unscoped_workgraph_tools_call(service, "workgraph_wait", &arguments)
        .await
        .expect_err("a wait on an item the caller is not entitled to");
    (refused.code, refused.message.replace(id, "<the id given>"))
}

const KINDS: [(&str, Option<&str>); 4] = [
    ("closed", None),
    ("evidence", None),
    ("closed", Some("checklist")),
    ("evidence", Some("checklist")),
];

/// A wait on an item id that lives under another grant is answered, for
/// every kind of wait, with the kind and the words of a wait on an id no
/// item has: the open item with entries and evidence, its entry and the
/// closed item of another namespace and of another realm all read as
/// nothing. Naming the other namespace or realm is refused for the name,
/// with the same words whatever the id. No wait is recorded.
async fn an_open_on_an_item_outside_the_grant_answers_as_for_an_id_no_item_has(fx: Fixture) {
    let other_namespace = items_under(&granted(&fx, REALM, OTHER_NAMESPACE)).await;
    let other_realm = items_under(&granted(&fx, OTHER_REALM, "default")).await;
    let none = json!({});

    for (until, on) in KINDS {
        let for_no_item = refusal_of_open(&fx.service, ABSENT_ITEM, until, on, &none).await;
        assert_eq!(
            for_no_item.0,
            WorkGraphToolErrorCode::NotFound,
            "{until} {on:?}: {for_no_item:?} ({})",
            fx.store_kind
        );
        for (parent, entry, closed) in [&other_namespace, &other_realm] {
            for hidden in [parent, entry, closed] {
                assert_eq!(
                    refusal_of_open(&fx.service, hidden.id.as_str(), until, on, &none).await,
                    for_no_item,
                    "a wait until {until} on {on:?} on an item of another grant ({})",
                    fx.store_kind
                );
            }
        }

        // A call that names the other namespace or realm is refused for
        // the name: the same answer for an id an item there has and for an
        // id nothing has.
        for (scope, (parent, _, closed)) in [
            (json!({ "namespace": OTHER_NAMESPACE }), &other_namespace),
            (json!({ "realm_id": OTHER_REALM }), &other_realm),
        ] {
            let for_no_item = refusal_of_open(&fx.service, ABSENT_ITEM, until, on, &scope).await;
            assert_ne!(
                for_no_item.0,
                WorkGraphToolErrorCode::NotFound,
                "the name of another grant is refused as a name: {for_no_item:?}"
            );
            for hidden in [parent, closed] {
                assert_eq!(
                    refusal_of_open(&fx.service, hidden.id.as_str(), until, on, &scope).await,
                    for_no_item,
                    "a wait that names another grant ({scope}) ({})",
                    fx.store_kind
                );
            }
        }
    }

    let page = fx
        .service
        .wait_status(meerkat_workgraph::WorkWaitStatusRequest::default())
        .await
        .expect("the status read");
    assert!(page.waits.is_empty(), "no wait was recorded: {page:?}");
    assert_eq!(fx.told(), 0, "{}", fx.store_kind);
}

/// One `workgraph_wait_status` read through `service`, as its answer or its
/// refusal with the id the caller gave taken out.
async fn status_read(service: &WorkGraphService, arguments: Value, id: &str) -> String {
    match handle_unscoped_workgraph_tools_call(service, "workgraph_wait_status", &arguments).await {
        Ok(answer) => format!("answer: {answer}"),
        Err(refused) => format!(
            "refusal: {:?}: {}",
            refused.code,
            refused.message.replace(id, "<the id given>")
        ),
    }
}

/// A status read by the id of a wait recorded under another grant is
/// answered as a read by a wait id nothing has, and a read by the id of an
/// item under another grant as a read by an item id nothing has: the wait
/// that waits there, the wait that ended there and their items all read as
/// nothing. The same reads under the grant that holds them answer the
/// waits, so the row reads what it says it reads.
async fn a_status_read_outside_the_grant_answers_as_for_an_id_nothing_has(fx: Fixture) {
    let theirs = granted(&fx, REALM, OTHER_NAMESPACE);
    let (parent, _entry, _closed) = items_under(&theirs).await;
    let open_a_wait = |until: &'static str| {
        let theirs = &theirs;
        let id = parent.id.clone();
        async move {
            let receipt = handle_unscoped_workgraph_tools_call(
                theirs,
                "workgraph_wait",
                &json!({
                    "id": id,
                    "until": until,
                    "deadline_at": Utc::now() + Duration::hours(1),
                    "waiter": waiter(),
                }),
            )
            .await
            .expect("a wait under the other grant");
            receipt["wait"]["wait_id"]
                .as_str()
                .expect("the wait's id")
                .to_string()
        }
    };
    let waiting = open_a_wait("closed").await;
    let ended = open_a_wait("evidence").await;
    let current = theirs
        .get(None, None, parent.id.clone())
        .await
        .expect("their item");
    handle_unscoped_workgraph_tools_call(
        &theirs,
        "workgraph_add_evidence",
        &json!({
            "id": current.id,
            "expected_revision": current.revision,
            "evidence": { "kind": "note", "id": "their-later-evidence" },
        }),
    )
    .await
    .expect("evidence under the other grant");

    let absent_wait = "wait_no-wait-has-this-id";
    let for_no_wait = status_read(
        &fx.service,
        json!({ "waiter": waiter(), "wait_id": absent_wait }),
        absent_wait,
    )
    .await;
    for hidden in [&waiting, &ended] {
        assert_eq!(
            status_read(
                &fx.service,
                json!({ "waiter": waiter(), "wait_id": hidden }),
                hidden,
            )
            .await,
            for_no_wait,
            "a read by the id of a wait of another grant ({})",
            fx.store_kind
        );
        // Under its own grant the same read answers the wait.
        let own = status_read(
            &theirs,
            json!({ "waiter": waiter(), "wait_id": hidden }),
            hidden,
        )
        .await;
        assert!(
            own.starts_with("answer: ") && own.contains("\"waits\":[{"),
            "{own}"
        );
    }

    let for_no_item = status_read(
        &fx.service,
        json!({ "waiter": waiter(), "id": ABSENT_ITEM }),
        ABSENT_ITEM,
    )
    .await;
    assert_eq!(
        status_read(
            &fx.service,
            json!({ "waiter": waiter(), "id": parent.id }),
            parent.id.as_str(),
        )
        .await,
        for_no_item,
        "a read by the id of an item of another grant ({})",
        fx.store_kind
    );
    assert_eq!(
        status_read(&fx.service, json!({ "waiter": waiter() }), ABSENT_ITEM).await,
        for_no_item,
        "the caller's own list holds no wait of another grant ({})",
        fx.store_kind
    );
}

/// The receipt and the status row of a wait on a checklist say of the
/// checklist only the one number the wait recorded: the entries' evidence
/// records counted together. They name no entry, no entry's title, no
/// evidence record and no count of one entry.
async fn a_checklist_waits_answers_name_no_entry_and_one_summed_count(fx: Fixture) {
    let parent = fx.item("checklist of two sourced entries").await;
    let mut named = Vec::new();
    for (title, evidence) in [
        ("first-entry-title", vec!["first-entry-source-a"]),
        (
            "second-entry-title",
            vec!["second-entry-source-a", "second-entry-source-b"],
        ),
    ] {
        let entry = fx.item(title).await;
        fx.link_entry(&entry, &parent).await;
        for id in &evidence {
            fx.add_evidence(&entry, id).await;
            named.push((*id).to_string());
        }
        named.push(title.to_string());
        named.push(entry.id.to_string());
    }

    let receipt = fx
        .try_wait(
            &parent,
            "evidence",
            Some("checklist"),
            Utc::now() + Duration::hours(1),
        )
        .await
        .expect("open the wait");
    assert_eq!(
        receipt.wait.evidence_count_at_open,
        Some(3),
        "the one number: the entries' records together ({})",
        fx.store_kind
    );
    let receipt_json = serde_json::to_string(&receipt).expect("receipt as JSON");
    let row_json = serde_json::to_string(&fx.status_row(&receipt.wait).await).expect("row as JSON");
    for (what, answer) in [("receipt", &receipt_json), ("status row", &row_json)] {
        for name in &named {
            assert!(
                !answer.contains(name.as_str()),
                "the {what} of a wait on a checklist names `{name}`: {answer} ({})",
                fx.store_kind
            );
        }
        assert!(
            answer.contains("\"evidence_count_at_open\":3"),
            "{what}: {answer}"
        );
    }
}
