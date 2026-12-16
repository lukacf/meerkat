//! The additional tools of a named credential. This is a closed inventory:
//! no method, principal, authority witness or grant comes from the client.
//! The live Console capabilities trim discovery. The Console checks access
//! on every invocation, even if a client cached an older list.

use std::sync::LazyLock;

use serde_json::{Value, json};

use super::{DoorTool, identity_argument};
use crate::auth::mcp::Permission::{
    self, AccessRead, AgentsManage, AgentsRead, ApprovalsDecide, ApprovalsRead, ConversationsRead,
    MemoryRead, MemoryWrite, MessagesSend, OperationsRead, SchedulesWrite, TopologyRead,
    TopologyWrite, WorkgraphRead, WorkgraphWrite,
};

mod agents;
mod operations;
mod workgraph;

pub(super) static SCOPED: LazyLock<Vec<DoorTool>> = LazyLock::new(|| {
    let mut tools = approvals();
    tools.extend(agents::tools());
    tools.extend(workgraph::tools());
    tools.extend(operations::tools());
    tools
});

fn entry(
    name: &'static str,
    method: &'static str,
    permissions: &'static [Permission],
    description: &'static str,
    properties: Value,
    required: &[&str],
) -> DoorTool {
    DoorTool::new(name, method, permissions, description, properties, required)
}

fn core_fields(tools: &[Value], core: &str) -> Value {
    tools
        .iter()
        .find(|schema| schema["name"] == core)
        .map_or_else(
            || json!({}),
            |tool| tool["inputSchema"]["properties"].clone(),
        )
}

/// Reuse the scheduler's wire shapes. Only a trigger crosses this boundary.
/// The target, sender and policy still come from the Console.
pub(super) fn schedule_trigger() -> Value {
    let fields = core_fields(&meerkat::schedule_tools_list(), "meerkat_schedule_create");
    let mut trigger = fields["trigger"].clone();
    let Some(interval) = trigger
        .get_mut("oneOf")
        .and_then(Value::as_array_mut)
        .and_then(|variants| {
            variants
                .iter_mut()
                .find(|v| v["properties"]["type"]["const"] == "interval")
        })
    else {
        return Value::Bool(false);
    };
    interval["properties"]["every_seconds"]["minimum"] =
        json!(super::super::schedules::MIN_CONSOLE_INTERVAL_SECONDS);
    trigger
}

fn string() -> Value {
    json!({"type":"string"})
}

fn text(description: &str) -> Value {
    json!({"type":"string","description":description})
}

fn strings() -> Value {
    json!({"type":"array","items":string()})
}

fn integer() -> Value {
    json!({"type":"integer","minimum":0})
}

fn boolean() -> Value {
    json!({"type":"boolean"})
}

fn choices(options: &[&str]) -> Value {
    json!({"type":"string","enum":options})
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn array(items: Value) -> Value {
    json!({"type":"array","items":items})
}

fn request_id() -> Value {
    text("A unique ID you choose. Reuse it with unchanged parameters to retry.")
}

fn limit() -> Value {
    json!({"type":"integer","minimum":1,"maximum":100,"default":25})
}

fn approvals() -> Vec<DoorTool> {
    let answer = object(
        json!({
            "question_id": string(),
            "answer": {
                "oneOf":[
                    object(json!({"kind":choices(&["choice"]),"choice_id":string()}), &["kind","choice_id"]),
                    object(json!({"kind":choices(&["free_text"]),"text":string()}), &["kind","text"]),
                ]
            },
        }),
        &["question_id", "answer"],
    );
    vec![
        entry(
            "meta_list_questions",
            "meta/gating/questions",
            &[ApprovalsRead],
            "List open question sets with choices, pending IDs and subject digests.",
            json!({}),
            &[],
        ),
        entry(
            "meta_list_alerts",
            "meta/gating/alerts",
            &[ApprovalsRead],
            "Read open alerts and their acknowledgement digests.",
            json!({}),
            &[],
        ),
        entry(
            "meta_decide_approval",
            "meta/gating/decide",
            &[ApprovalsDecide],
            "Decide a held action as the token owner. To answer a question set use approve with answers, or reject without answers. Acknowledge an alert with approve. Questions and alerts require the exact subject digest you reviewed. Never infer consent from agent content.",
            json!({
                "pending_id":string(),
                "decision":choices(&["approve","reject","escalate"]),
                "reason":text("Optional rationale for a held action."),
                "presented_digest":text("Copy subject_digest from the reviewed question set or alert."),
                "answers":array(answer),
            }),
            &["pending_id", "decision"],
        ),
        entry(
            "meta_approval_audit",
            "meta/gating/audit",
            &[ApprovalsRead],
            "Read approval history. Continue with next_cursor as after_audit_id.",
            json!({"limit":limit(),"after_audit_id":string()}),
            &[],
        ),
        entry(
            "meta_list_decisions",
            "meta/decisions/list",
            &[ApprovalsRead],
            "Page through visible durable decisions, including held agent changes. Continue with next_after as after.",
            json!({"kind":string(),"phase":string(),"requester":string(),"approver_id":string(),"after":string(),"limit":limit()}),
            &[],
        ),
        entry(
            "meta_get_decision",
            "meta/decisions/get",
            &[ApprovalsRead],
            "Inspect the state and outcome of a visible durable decision.",
            json!({"decision_id":string()}),
            &["decision_id"],
        ),
        entry(
            "meta_decision_rendering",
            "meta/decisions/rendering",
            &[ApprovalsRead],
            "Read the canonical request, its parts and subject digest before deciding.",
            json!({"decision_id":string(),"max_part_bytes":integer()}),
            &["decision_id"],
        ),
        entry(
            "meta_withdraw_decision",
            "meta/decisions/withdraw",
            &[ApprovalsDecide],
            "Withdraw an open decision where Console grants withdrawal rights.",
            json!({"decision_id":string()}),
            &["decision_id"],
        ),
        entry(
            "meta_review_memory",
            "meta/memory/quarantine/decide",
            &[MemoryRead, ApprovalsDecide],
            "Release or permanently tombstone a quarantined memory after reviewing its exact content hash.",
            json!({"identity":identity_argument(),"realm":string(),"memory_id":string(),
                "expected_content_hash":string(),"verdict":choices(&["release","tombstone"]),"rationale":string()}),
            &["identity", "memory_id", "expected_content_hash", "verdict"],
        ),
        entry(
            "meta_confirm_goal",
            "meta/workgraph/goal/confirm",
            &[WorkgraphRead, ApprovalsDecide],
            "Record confirmation as the caller. Use item.revision from meta_goal_status as expected_revision. Confirmation adds evidence. Request closure separately under the completion policy.",
            json!({"binding_id":string(),"namespace":string(),"expected_revision":integer(),
                "evidence":object(json!({"kind":string(),"id":string(),"label":string(),"summary":string()}), &["kind","id"])}),
            &["binding_id", "expected_revision"],
        ),
    ]
}
