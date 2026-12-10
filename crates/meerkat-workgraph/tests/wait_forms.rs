//! The stored and answered forms of a wait, once a wait can be for evidence
//! and on a checklist.
//!
//! A wait for the close of an item itself keeps the form it had before
//! those additions, byte for byte: its stored row, the receipt of
//! `workgraph_wait` and its row in the status read carry no new member, and
//! a row stored in that form reads as an item wait for a close. The new
//! members (`on`, `evidence_count_at_open`, and the machine state's
//! `evidence_baseline`) appear only on the waits they describe.

#![allow(clippy::expect_used, clippy::panic)]

#[macro_use]
mod wait_condition_support;

use chrono::{Duration, Utc};
use meerkat_workgraph::{
    GoalAttentionTarget, WorkGraphToolErrorCode, WorkWait, WorkWaitCondition, WorkWaitOn,
    WorkWaitStatusRequest, handle_unscoped_workgraph_tools_call,
    offered_unscoped_workgraph_tools_list,
};
use serde_json::{Value, json};
use wait_condition_support::{Fixture, waiter};

over_both_stores!(
    the_receipt_and_the_status_row_of_an_item_wait_for_a_close_keep_their_bytes,
    the_new_members_appear_on_the_new_forms_and_nowhere_else,
    the_tool_reads_the_new_values_and_refuses_unknown_ones,
    an_ended_item_wait_for_a_close_says_how_it_ended_by_its_state_alone,
);

fn js<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("a member as JSON")
}

/// The JSON of a waiting wait for the close of an item itself, member by
/// member in the order and with the members the form had before a wait
/// could be for evidence or on a checklist. The values are the wait's own.
fn earlier_form_of(wait: &WorkWait) -> String {
    format!(
        concat!(
            r#"{{"wait_id":{},"realm_id":{},"namespace":{},"item_id":{},"waiter":{},"#,
            r#""until":"closed","deadline_at":{},"status":{{"state":"waiting"}},"#,
            r#""created_at":{},"machine_state":{{"lifecycle_phase":"waiting","revision":1,"#,
            r#""deadline_utc_ms":{},"ended_at_utc_ms":null,"waiter_wake":null,"#,
            r#""waiter_wake_delivered":false,"owner_wake":null,"owner_wake_delivered":false,"#,
            r#""waiter_wake_undeliverable":false,"owner_wake_undeliverable":false,"#,
            r#""waiter_wake_owner_not_found":false,"owner_wake_owner_not_found":false}}}}"#,
        ),
        js(&wait.wait_id),
        js(&wait.realm_id),
        js(&wait.namespace),
        js(&wait.item_id),
        js(&wait.waiter),
        js(&wait.deadline_at),
        js(&wait.created_at),
        wait.machine_state
            .deadline_utc_ms
            .expect("an opened wait holds its deadline"),
    )
}

fn status_request() -> WorkWaitStatusRequest {
    let waiter: GoalAttentionTarget = serde_json::from_value(waiter()).expect("the waiter");
    WorkWaitStatusRequest::of_waiter(waiter)
}

/// The receipt of a wait for the close of an item itself, the wait as the
/// store holds it, and its row in the status read are byte-equal to the
/// forms they had before the additions: no `on`, no
/// `evidence_count_at_open`, no `evidence_baseline`.
async fn the_receipt_and_the_status_row_of_an_item_wait_for_a_close_keep_their_bytes(fx: Fixture) {
    let item = fx.item("report somebody waits for").await;
    let receipt = fx
        .try_wait(&item, "closed", None, Utc::now() + Duration::hours(1))
        .await
        .expect("open the wait");
    let wait_json = earlier_form_of(&receipt.wait);
    assert_eq!(
        js(&receipt),
        format!(
            r#"{{"wait":{wait_json},"timer_schedule_id":{},"waiter_wake":"owed_only","delivered_recipient_kinds":[]}}"#,
            js(&receipt.timer_schedule_id),
        ),
        "the receipt ({})",
        fx.store_kind
    );
    assert_eq!(
        js(&fx.stored(&receipt.wait).await),
        wait_json,
        "the stored wait ({})",
        fx.store_kind
    );

    let page = fx
        .service
        .wait_status(status_request())
        .await
        .expect("the status read");
    assert_eq!(page.waits.len(), 1, "{}", fx.store_kind);
    assert_eq!(
        js(&page.waits[0]),
        format!(
            concat!(
                r#"{{"wait_id":{},"item_id":{},"until":"closed","deadline_at":{},"#,
                r#""created_at":{},"state":"waiting","waiter_wake":"not_owed","#,
                r#""owner_wake":"not_owed"}}"#,
            ),
            js(&receipt.wait.wait_id),
            js(&receipt.wait.item_id),
            js(&receipt.wait.deadline_at),
            js(&receipt.wait.created_at),
        ),
        "the status row ({})",
        fx.store_kind
    );

    // An explicit `on: "item"` is the same wait.
    let explicit = fx
        .try_wait(
            &item,
            "closed",
            Some("item"),
            Utc::now() + Duration::hours(1),
        )
        .await
        .expect("open the wait");
    assert_eq!(
        js(&explicit.wait),
        earlier_form_of(&explicit.wait),
        "{}",
        fx.store_kind
    );
}

/// The status row of a wait for the close of the item itself carries no
/// `ended_by` when the wait has ended, by the close or by the deadline: its
/// `state` says how it ended, and its row keeps the members it had.
async fn an_ended_item_wait_for_a_close_says_how_it_ended_by_its_state_alone(fx: Fixture) {
    let deadline = Utc::now() + Duration::hours(1);
    let closed = fx.item("report closed in time").await;
    let met = fx.wait(&closed, "closed", None, deadline).await;
    fx.close(&closed, meerkat_workgraph::WorkStatus::Completed)
        .await;
    fx.assert_ended_for_the_waiter(
        &met,
        &closed,
        meerkat_workgraph::WorkWaitWakeReason::ConditionMet,
    )
    .await;

    let late = fx.item("report that ran late").await;
    let timed_out = fx.wait(&late, "closed", None, deadline).await;
    fx.observe(&timed_out, deadline + Duration::seconds(1))
        .await;
    fx.assert_status_reads(
        &timed_out,
        "timed_out",
        Some(meerkat_workgraph::WorkWaitWakeReason::DeadlinePassed),
    )
    .await;

    for (wait, state) in [(&met, "satisfied"), (&timed_out, "timed_out")] {
        let row = serde_json::to_value(fx.status_row(wait).await).expect("row as JSON");
        let mut members: Vec<&str> = row
            .as_object()
            .expect("a row is an object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            [
                "created_at",
                "deadline_at",
                "ended_at",
                "item_id",
                "owner_wake",
                "state",
                "until",
                "wait_id",
                "waiter_wake",
            ],
            "the members of an ended item wait for a close ({state}, {})",
            fx.store_kind
        );
    }
}

/// What a wait and its status row show of the new members, as JSON: `on`,
/// `evidence_count_at_open`, and the wait's machine state's baseline.
async fn new_members(fx: &Fixture, wait: &WorkWait) -> (Value, Value) {
    let stored = serde_json::to_value(fx.stored(wait).await).expect("wait as JSON");
    let mut request = status_request();
    request.wait_id = Some(wait.wait_id.clone());
    let page = fx
        .service
        .wait_status(request)
        .await
        .expect("the status read");
    assert_eq!(page.waits.len(), 1, "{}", fx.store_kind);
    let row = serde_json::to_value(&page.waits[0]).expect("row as JSON");
    (
        json!({
            "until": stored["until"],
            "on": stored.get("on"),
            "evidence_count_at_open": stored.get("evidence_count_at_open"),
            "evidence_baseline": stored["machine_state"].get("evidence_baseline"),
        }),
        json!({
            "until": row["until"],
            "on": row.get("on"),
            "evidence_count_at_open": row.get("evidence_count_at_open"),
        }),
    )
}

/// Each new form shows the members that describe it and no other: a wait
/// for evidence its count, a wait on a checklist its `on`, and a wait for
/// evidence on a checklist both. A member that does not apply is absent,
/// not null.
async fn the_new_members_appear_on_the_new_forms_and_nowhere_else(fx: Fixture) {
    let deadline = Utc::now() + Duration::hours(1);
    let parent = fx.item("checklist").await;
    let entry = fx.item("its entry").await;
    fx.link_entry(&entry, &parent).await;
    fx.add_evidence(&parent, "held-by-the-parent").await;
    fx.add_evidence(&parent, "also-held-by-the-parent").await;
    fx.add_evidence(&entry, "held-by-the-entry").await;

    let for_evidence = fx.wait(&parent, "evidence", None, deadline).await;
    assert_eq!(for_evidence.until, WorkWaitCondition::Evidence);
    assert_eq!(for_evidence.on, WorkWaitOn::Item);
    assert_eq!(
        new_members(&fx, &for_evidence).await,
        (
            json!({
                "until": "evidence",
                "on": null,
                "evidence_count_at_open": 2,
                "evidence_baseline": 2,
            }),
            json!({ "until": "evidence", "on": null, "evidence_count_at_open": 2 }),
        ),
        "a wait for evidence on the item ({})",
        fx.store_kind
    );

    let on_checklist = fx
        .wait(&parent, "closed", Some("checklist"), deadline)
        .await;
    assert_eq!(
        new_members(&fx, &on_checklist).await,
        (
            json!({
                "until": "closed",
                "on": "checklist",
                "evidence_count_at_open": null,
                "evidence_baseline": null,
            }),
            json!({ "until": "closed", "on": "checklist", "evidence_count_at_open": null }),
        ),
        "a wait for the close of the checklist ({})",
        fx.store_kind
    );

    let for_checklist_evidence = fx
        .wait(&parent, "evidence", Some("checklist"), deadline)
        .await;
    assert_eq!(
        new_members(&fx, &for_checklist_evidence).await,
        (
            json!({
                "until": "evidence",
                "on": "checklist",
                "evidence_count_at_open": 1,
                "evidence_baseline": 1,
            }),
            json!({ "until": "evidence", "on": "checklist", "evidence_count_at_open": 1 }),
        ),
        "a wait for evidence on the checklist ({})",
        fx.store_kind
    );
    // The new members stand after the members the forms had: the stored
    // wait's after its machine state, the status row's after its wakes.
    let stored = js(&fx.stored(&for_checklist_evidence).await);
    assert!(
        stored.ends_with(concat!(
            r#""owner_wake_owner_not_found":false,"evidence_baseline":1,"#,
            r#""judged_over_entries":true},"on":"checklist","evidence_count_at_open":1}"#,
        )),
        "the stored wait ({}): {stored}",
        fx.store_kind
    );
    let mut request = status_request();
    request.wait_id = Some(for_checklist_evidence.wait_id.clone());
    let page = fx
        .service
        .wait_status(request)
        .await
        .expect("the status read");
    let row = js(&page.waits[0]);
    assert!(
        row.ends_with(concat!(
            r#""state":"waiting","waiter_wake":"not_owed","owner_wake":"not_owed","#,
            r#""on":"checklist","evidence_count_at_open":1}"#,
        )),
        "the status row ({}): {row}",
        fx.store_kind
    );

    let for_a_close = fx.wait(&parent, "closed", None, deadline).await;
    assert_eq!(
        new_members(&fx, &for_a_close).await,
        (
            json!({
                "until": "closed",
                "on": null,
                "evidence_count_at_open": null,
                "evidence_baseline": null,
            }),
            json!({ "until": "closed", "on": null, "evidence_count_at_open": null }),
        ),
        "a wait for the close of the item ({})",
        fx.store_kind
    );
}

/// The raw tool offers `until` with its two values and the optional `on`
/// with its two, reads them, and refuses a value it does not know without
/// opening a wait.
async fn the_tool_reads_the_new_values_and_refuses_unknown_ones(fx: Fixture) {
    let tools = offered_unscoped_workgraph_tools_list(&fx.service);
    let wait_tool = tools
        .iter()
        .find(|tool| tool["name"] == "workgraph_wait")
        .expect("the wait is offered while a timer is installed");
    let schema = &wait_tool["inputSchema"];
    assert_eq!(
        schema["properties"]["until"]["enum"],
        json!(["closed", "evidence"]),
        "{schema}"
    );
    assert_eq!(
        schema["properties"]["on"]["enum"],
        json!(["item", "checklist"]),
        "{schema}"
    );
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("the required arguments")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(required.contains(&"until"), "{schema}");
    assert!(
        !required.contains(&"on"),
        "`on` is optional and defaults to the item: {schema}"
    );

    let parent = fx.item("checklist").await;
    let entry = fx.item("its entry").await;
    fx.link_entry(&entry, &parent).await;
    let deadline = (Utc::now() + Duration::hours(1)).to_rfc3339();
    let arguments = |until: &str, on: Option<&str>| {
        let mut arguments = json!({
            "id": parent.id,
            "until": until,
            "deadline_at": deadline,
            "waiter": waiter(),
        });
        if let Some(on) = on {
            arguments["on"] = json!(on);
        }
        arguments
    };

    let receipt = handle_unscoped_workgraph_tools_call(
        &fx.service,
        "workgraph_wait",
        &arguments("evidence", Some("checklist")),
    )
    .await
    .expect("a wait for evidence on the checklist through the tool");
    assert_eq!(receipt["wait"]["until"], "evidence", "{receipt}");
    assert_eq!(receipt["wait"]["on"], "checklist", "{receipt}");
    assert_eq!(receipt["wait"]["evidence_count_at_open"], 0, "{receipt}");

    let receipt = handle_unscoped_workgraph_tools_call(
        &fx.service,
        "workgraph_wait",
        &arguments("evidence", None),
    )
    .await
    .expect("a wait for evidence on the item through the tool");
    assert_eq!(receipt["wait"]["until"], "evidence", "{receipt}");
    assert!(receipt["wait"].get("on").is_none(), "{receipt}");

    for (until, on) in [
        ("opened", None),
        ("closed", Some("entries")),
        ("evidence", Some("")),
    ] {
        let refused = handle_unscoped_workgraph_tools_call(
            &fx.service,
            "workgraph_wait",
            &arguments(until, on),
        )
        .await
        .expect_err("a value the tool does not know");
        assert_eq!(
            refused.code,
            WorkGraphToolErrorCode::InvalidArguments,
            "until {until:?} on {on:?}: {refused:?} ({})",
            fx.store_kind
        );
    }
    let page = fx
        .service
        .wait_status(status_request())
        .await
        .expect("the status read");
    assert_eq!(
        page.waits.len(),
        2,
        "only the two accepted calls opened a wait ({})",
        fx.store_kind
    );
}

/// A wait row stored in the form a build before these additions wrote reads
/// as a wait for the close of the item itself, and is written back as it
/// was read.
#[test]
fn a_wait_of_the_earlier_stored_form_reads_as_an_item_wait_for_a_close() {
    let stored = concat!(
        r#"{"wait_id":"wait_018f3c5e-earlier","realm_id":"wait-realm","namespace":"default","#,
        r#""item_id":"wi_earlier","waiter":{"kind":"owner","owner_key":{"kind":"label","id":"waiting-worker"}},"#,
        r#""until":"closed","deadline_at":"2026-12-02T12:00:00Z","status":{"state":"waiting"},"#,
        r#""created_at":"2026-12-02T11:00:00Z","machine_state":{"lifecycle_phase":"waiting","revision":1,"#,
        r#""deadline_utc_ms":1796212800000,"ended_at_utc_ms":null,"waiter_wake":null,"#,
        r#""waiter_wake_delivered":false,"owner_wake":null,"owner_wake_delivered":false,"#,
        r#""waiter_wake_undeliverable":false,"owner_wake_undeliverable":false,"#,
        r#""waiter_wake_owner_not_found":false,"owner_wake_owner_not_found":false}}"#,
    );
    let wait: WorkWait = serde_json::from_str(stored).expect("the earlier form reads");
    assert_eq!(wait.until, WorkWaitCondition::Closed);
    assert_eq!(wait.on, WorkWaitOn::Item);
    assert_eq!(wait.evidence_count_at_open, None);
    assert_eq!(wait.machine_state.evidence_baseline, None);
    meerkat_workgraph::WorkWaitMachine::validate_projection(&wait)
        .expect("the wait matches its lifecycle state");
    assert_eq!(
        js(&wait),
        stored,
        "the wait is written back in the form it was read in"
    );
}

/// The same over the SQLite store: a row of the earlier form, put into the
/// wait table as a build before these additions wrote it, is read by the
/// status read as an item wait for a close, and the close of its item ends
/// it.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_stored_row_of_the_earlier_form_is_served_as_an_item_wait_for_a_close() {
    let fx = wait_condition_support::sqlite();
    let path = fx.path.clone().expect("the SQLite store's file");
    let item = fx.item("report waited for since an earlier build").await;
    // One wait through the store provisions the wait table and shows the
    // row a wait for a close is stored as.
    let template = fx
        .wait(&item, "closed", None, Utc::now() + Duration::hours(1))
        .await;
    let earlier_id = "wait_written-by-an-earlier-build";
    let earlier_json = earlier_form_of(&template).replace(template.wait_id.as_str(), earlier_id);
    let conn = rusqlite::Connection::open(&path).expect("open the file");
    let copied = conn
        .execute(
            "INSERT INTO workgraph_waits
                (realm_id, namespace, wait_id, item_id, waiting, undelivered_wakes, revision,
                 created_at_utc, deadline_utc_ms, wait_json)
             SELECT realm_id, namespace, ?1, item_id, waiting, undelivered_wakes, revision,
                    created_at_utc, deadline_utc_ms, ?2
               FROM workgraph_waits WHERE wait_id = ?3",
            rusqlite::params![earlier_id, earlier_json, template.wait_id.as_str()],
        )
        .expect("store a row of the earlier form");
    assert_eq!(copied, 1);
    drop(conn);

    let mut request = status_request();
    request.wait_id =
        Some(serde_json::from_value(json!(earlier_id)).expect("the earlier wait's id"));
    let page = fx
        .service
        .wait_status(request)
        .await
        .expect("the status read");
    assert_eq!(page.waits.len(), 1);
    let row = &page.waits[0];
    assert_eq!(row.until, WorkWaitCondition::Closed);
    assert_eq!(row.on, WorkWaitOn::Item);
    assert_eq!(row.evidence_count_at_open, None);

    fx.close(&item, meerkat_workgraph::WorkStatus::Completed)
        .await;
    let owed = fx.owed().await;
    assert_eq!(
        owed.len(),
        2,
        "the close ended both waits on the item: {owed:?}"
    );
    assert!(
        owed.iter().any(|wake| wake.wait_id.as_str() == earlier_id),
        "{owed:?}"
    );
}
