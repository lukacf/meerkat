//! Closing a `blocked` work item, through the tools as a session is given
//! them: the session adapter over the tool surface, with the runtime
//! identity of the calling session in the dispatch context.
//!
//! A blocked item holds no claim and takes none, so it leaves `blocked` by a
//! close alone. Three things decide that close, and the rows keep them apart:
//! the lifecycle (the item is blocked, at the revision the caller read), the
//! caller (any session that has the tools and is given the item; holding a
//! claim is no condition) and the evidence (the item's completion policy,
//! for `completed` only).
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, SessionId, ToolDispatchContext};
use serde_json::{Value, json};

use crate::{
    CurrentSessionWorkGraphToolDispatcher, GoalConfirmRequest, GoalCreateRequest,
    MemoryWorkGraphStore, WorkAttentionBindingId, WorkEvidenceRef, WorkGraphService,
    WorkGraphToolSurface, WorkOwnerKey, WorkStatus,
};

/// The session that parks an item.
const PARKING: &str = "019e63c2-0000-7000-8000-0000000000d1";
/// The session that closes it. It parked nothing and claims nothing.
const CLOSING: &str = "019e63c2-0000-7000-8000-0000000000d2";
/// The session a goal is bound to. It makes no call in these rows.
const BOUND: &str = "019e63c2-0000-7000-8000-0000000000d3";

fn session(id: &str) -> SessionId {
    SessionId::parse(id).expect("session id")
}

/// One tool call of the session `id` over `service`, through the WorkGraph
/// tools as that session's build wraps them, answered or refused.
async fn try_call(
    service: &WorkGraphService,
    id: &str,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    let tools = CurrentSessionWorkGraphToolDispatcher::new(
        Arc::new(WorkGraphToolSurface::new(service.clone())),
        session(id),
    );
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let context = ToolDispatchContext::default().with_runtime_identity(session(id), None);
    let outcome = tools
        .dispatch_with_context(
            ToolCallView {
                id: "blocked-close-call",
                name,
                args: &raw,
            },
            &context,
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON"))
}

async fn call(service: &WorkGraphService, id: &str, name: &str, args: Value) -> Value {
    try_call(service, id, name, args.clone())
        .await
        .unwrap_or_else(|error| panic!("{name} {args}: {error}"))
}

/// The item `item_id` as `workgraph_get` answers it to the session `id`.
async fn read(service: &WorkGraphService, id: &str, item_id: &str) -> Value {
    call(service, id, "workgraph_get", json!({ "id": item_id })).await["item"].clone()
}

/// The id and the revision of the item a write answered whole.
fn written(answer: &Value) -> (String, u64) {
    (
        answer["item"]["id"].as_str().expect("item id").to_string(),
        answer["item"]["revision"].as_u64().expect("item revision"),
    )
}

/// The events of `item_id` as `workgraph_events` answers them to the closing
/// session, each as its kind and the session that wrote it.
async fn events_of(service: &WorkGraphService, item_id: &str) -> Vec<(String, String)> {
    call(service, CLOSING, "workgraph_events", json!({})).await["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["item_id"] == json!(item_id))
        .map(|event| {
            (
                event["kind"].as_str().expect("event kind").to_string(),
                event["actor"]["id"].as_str().unwrap_or("-").to_string(),
            )
        })
        .collect()
}

/// How an item comes to be blocked.
#[derive(Debug, Clone, Copy)]
enum Parked {
    /// Created open, then blocked with `workgraph_block`.
    ByBlock,
    /// Created with `status: "blocked"`.
    AtCreation,
}

/// A blocked item of the parking session: its id and its revision.
async fn parked_item(service: &WorkGraphService, how: Parked, title: &str) -> (String, u64) {
    match how {
        Parked::AtCreation => written(
            &call(
                service,
                PARKING,
                "workgraph_create",
                json!({ "title": title, "status": "blocked", "answer": "full" }),
            )
            .await,
        ),
        Parked::ByBlock => {
            let (id, revision) = written(
                &call(
                    service,
                    PARKING,
                    "workgraph_create",
                    json!({ "title": title, "answer": "full" }),
                )
                .await,
            );
            written(
                &call(
                    service,
                    PARKING,
                    "workgraph_block",
                    json!({ "id": id, "expected_revision": revision, "answer": "full" }),
                )
                .await,
            )
        }
    }
}

/// A BLOCKED ITEM IS CLOSED FROM `blocked`, WITH NO CLAIM. Whether it was
/// blocked with `workgraph_block` or created blocked, it holds no claim and
/// refuses one, and a session that neither parked it nor claimed anything
/// closes it with each terminal status at the revision it read. The item's
/// history holds no claim, and the close is recorded for the session that
/// made it.
#[tokio::test]
async fn a_blocked_item_closes_from_blocked_with_each_terminal_status_and_no_claim() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    for how in [Parked::ByBlock, Parked::AtCreation] {
        for status in ["completed", "cancelled", "failed"] {
            let (id, revision) =
                parked_item(&service, how, &format!("parked, to end as {status}")).await;

            // Blocked, and held by nobody.
            let parked = read(&service, CLOSING, &id).await;
            assert_eq!(parked["status"], "blocked", "{how:?}, {status}");
            assert!(
                parked.get("owner").is_none_or(Value::is_null)
                    && parked.get("claim").is_none_or(Value::is_null),
                "a blocked item holds no claim ({how:?}, {status}): {parked}"
            );

            // It takes no claim: the attempt is refused and writes nothing.
            let claim = try_call(
                &service,
                CLOSING,
                "workgraph_claim",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "owner": { "key": WorkOwnerKey::session(CLOSING).expect("session key") },
                }),
            )
            .await;
            assert!(
                claim.is_err(),
                "a blocked item cannot be claimed ({how:?}, {status}): {claim:?}"
            );
            assert_eq!(
                read(&service, CLOSING, &id).await["revision"],
                json!(revision),
                "a refused claim writes nothing ({how:?}, {status})"
            );

            // The close, by a session that holds no claim.
            let closed = call(
                &service,
                CLOSING,
                "workgraph_close",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "status": status,
                    "answer": "full",
                }),
            )
            .await;
            assert_eq!(closed["item"]["status"], status, "{how:?}");

            let parked_by = |kind: &str| (kind.to_string(), PARKING.to_string());
            let mut history = vec![parked_by("created")];
            if matches!(how, Parked::ByBlock) {
                history.push(parked_by("blocked"));
            }
            history.push(("closed".to_string(), CLOSING.to_string()));
            assert_eq!(
                events_of(&service, &id).await,
                history,
                "the item was never claimed, and its close names the session that made it \
                 ({how:?}, {status})"
            );
        }
    }
}

/// A goal under `host_confirmed`, bound to another session, with its item
/// blocked: the item's id and revision, and the goal's binding.
async fn blocked_host_confirmed_goal(
    service: &WorkGraphService,
    title: &str,
) -> (String, u64, WorkAttentionBindingId) {
    let request: GoalCreateRequest = serde_json::from_value(json!({
        "title": title,
        "target": { "kind": "session", "session_id": BOUND },
        "completion_policy": { "kind": "host_confirmed" },
    }))
    .expect("goal create request");
    let goal = service.create_goal(request).await.expect("create goal");
    let (id, revision) = written(
        &call(
            service,
            PARKING,
            "workgraph_block",
            json!({
                "id": goal.item.id,
                "expected_revision": goal.item.revision,
                "answer": "full",
            }),
        )
        .await,
    );
    (id, revision, goal.attention.binding_id)
}

/// THE EVIDENCE A CLOSE NEEDS IS THE COMPLETION POLICY'S, FOR `completed`
/// ONLY. A blocked goal under `host_confirmed` that no host confirmed is
/// refused `completed`, with nothing written, and admitted `failed` and
/// `cancelled` as it stands. Once the host confirmed it, still blocked, the
/// same close as `completed` is admitted.
#[tokio::test]
async fn a_blocked_goal_under_host_confirmed_is_refused_completed_and_admitted_failed() {
    let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
    let close = |id: &str, revision: u64, status: &str| {
        json!({
            "id": id,
            "expected_revision": revision,
            "status": status,
            "answer": "full",
        })
    };

    // Not confirmed: `completed` is refused as a transition the item's
    // lifecycle does not admit, and the item stands as it was.
    let (id, revision, _) = blocked_host_confirmed_goal(&service, "unconfirmed").await;
    let refused = try_call(
        &service,
        CLOSING,
        "workgraph_close",
        close(&id, revision, "completed"),
    )
    .await
    .expect_err("an unconfirmed goal must not close as completed");
    assert!(
        refused.contains("code invalid_transition"),
        "the refusal is the lifecycle machine's: {refused}"
    );
    let standing = read(&service, CLOSING, &id).await;
    assert_eq!(
        (&standing["status"], &standing["revision"]),
        (&json!("blocked"), &json!(revision)),
        "a refused close writes nothing"
    );

    // The same item, with the same nothing confirmed, closes as `failed`.
    let failed = call(
        &service,
        CLOSING,
        "workgraph_close",
        close(&id, revision, "failed"),
    )
    .await;
    assert_eq!(failed["item"]["status"], "failed");

    // And so does one like it as `cancelled`.
    let (id, revision, _) = blocked_host_confirmed_goal(&service, "unconfirmed, dropped").await;
    let cancelled = call(
        &service,
        CLOSING,
        "workgraph_close",
        close(&id, revision, "cancelled"),
    )
    .await;
    assert_eq!(cancelled["item"]["status"], "cancelled");

    // Confirmed by the host while blocked: `completed` is admitted.
    let (id, revision, binding_id) = blocked_host_confirmed_goal(&service, "confirmed").await;
    let confirmed = service
        .goal_confirm(GoalConfirmRequest {
            binding_id,
            realm_id: None,
            namespace: None,
            expected_revision: revision,
            evidence: WorkEvidenceRef::new("host_confirmation", "acceptance-1"),
            principal: None,
            trusted_principal: None,
        })
        .await
        .expect("the host confirms a blocked goal");
    assert_eq!(confirmed.item.status, WorkStatus::Blocked);
    let completed = call(
        &service,
        CLOSING,
        "workgraph_close",
        close(&id, confirmed.item.revision, "completed"),
    )
    .await;
    assert_eq!(completed["item"]["status"], "completed");
}
