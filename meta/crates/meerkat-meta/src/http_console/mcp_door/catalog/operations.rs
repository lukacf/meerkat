//! Operations exposed by the schedule, topology, signals, diagnostics,
//! access and memory panels. Access administration stays with the person.

use super::*;

pub(super) fn tools() -> Vec<DoorTool> {
    let (mut schedule, _) = super::super::create_schedule_arguments();
    let (revision, _) = super::super::resume_schedule_arguments();
    if let (Some(schedule), Some(revision)) = (schedule.as_object_mut(), revision.as_object()) {
        schedule.extend(revision.clone());
    }
    let endpoint = object(
        json!({"identity":identity_argument(),"authority":string()}),
        &["identity"],
    );
    let edge = object(json!({"a":endpoint,"b":endpoint}), &["a", "b"]);
    let operation = object(
        json!({"action":choices(&["connect","disconnect","reconnect"]),"edge":edge}),
        &["action", "edge"],
    );
    let plan = json!({"expected_revision":integer(),"operations":array(operation)});
    let mut apply = plan.clone();
    apply["idempotency_key"] = request_id();
    apply["reason"] = string();
    apply["risk_tier"] = string();
    let mut tools = vec![
        entry(
            "meta_update_schedule",
            "meta/schedule/update",
            &[SchedulesWrite, MessagesSend],
            "Change a scheduled message as the caller. Check its revision. Only set take_over_sender to deliberately replace the original sender.",
            schedule,
            &["identity", "schedule_id", "expected_revision"],
        ),
        entry(
            "meta_status",
            "meta/status",
            &[OperationsRead],
            "Read runtime configuration, service health and operational state.",
            json!({}),
            &[],
        ),
        entry(
            "meta_team_health",
            "meta/mob_status",
            &[OperationsRead],
            "Read work in flight, parked deliveries and health of visible members. Optionally select up to 256 names.",
            json!({"members":{"type":"array","maxItems":256,"items":string()}}),
            &[],
        ),
        entry(
            "meta_events",
            "meta/mob_events/query",
            &[OperationsRead],
            "Read activity and diagnostic signals after a sequence. Filter by actor, run, types or time range.",
            json!({"after_seq":integer(),"run_id":string(),"step_id":string(),"identity":identity_argument(),
                "member_id":string(),"event_types":strings(),"since_ms":integer(),"until_ms":integer()}),
            &[],
        ),
        entry(
            "meta_audit",
            "meta/console/audit",
            &[OperationsRead],
            "Read visible changes or tool call audit rows, oldest first. Pass next_after_seq as after_seq.",
            json!({"log":choices(&["changes","tool_calls"]),"after_seq":integer()}),
            &[],
        ),
        entry(
            "meta_storage_health",
            "meta/storage/doctor",
            &[OperationsRead],
            "Diagnose the gateway's own storage. Requires runtime administration access. Page through findings first, then inventory.",
            json!({}),
            &[],
        ),
        entry(
            "meta_routes",
            "meta/routing/routes/list",
            &[TopologyRead],
            "List visible delivery routes and channels.",
            json!({}),
            &[],
        ),
        entry(
            "meta_deliveries",
            "meta/delivery/history",
            &[TopologyRead],
            "Inspect the latest visible delivery outcomes. Payloads can contain messages and approval requests. Set include_payload only with conversations_read and approvals_read.",
            json!({"limit":limit(),"include_payload":{"type":"boolean","default":false}}),
            &[],
        ),
        entry(
            "meta_topology",
            "meta/topology/query",
            &[TopologyRead],
            "Page through visible nodes then edges at the current revision, including allowed link changes. Set identity for just that agent and its incident edges.",
            json!({"identity":identity_argument()}),
            &[],
        ),
        entry(
            "meta_plan_topology",
            "meta/topology/plan",
            &[TopologyRead],
            "Preview a proposed set of peer changes at the revision you read.",
            plan,
            &["expected_revision", "operations"],
        ),
        entry(
            "meta_apply_topology",
            "meta/topology/apply",
            &[TopologyWrite],
            "Apply peer connections, disconnections or reconnections after planning. Current access and topology policy still apply.",
            apply,
            &["expected_revision", "operations", "idempotency_key"],
        ),
        entry(
            "meta_topology_operation",
            "meta/topology/operation/get",
            &[TopologyRead],
            "Inspect a topology change and its outcome.",
            json!({"operation_id":string()}),
            &["operation_id"],
        ),
        entry(
            "meta_topology_audit",
            "meta/topology/audit/query",
            &[TopologyRead],
            "Read visible topology changes after a sequence.",
            json!({"after_seq":integer()}),
            &[],
        ),
        entry(
            "meta_access_status",
            "meta/access/status",
            &[AccessRead],
            "Read access control status and your administration rights.",
            json!({}),
            &[],
        ),
        entry(
            "meta_access_policy",
            "meta/access/get",
            &[AccessRead],
            "Inspect visible access rules and groups. Requires Console access administration.",
            json!({}),
            &[],
        ),
        entry(
            "meta_preview_access",
            "meta/access/preview",
            &[AccessRead],
            "Check how a rule applies to a subject and optional agent. This cannot grant rights.",
            json!({"subject":string(),"action":string(),"identity":identity_argument()}),
            &["action"],
        ),
    ];
    tools.extend(memory());
    tools
}

fn memory() -> Vec<DoorTool> {
    use crate::rpc::memory_methods::{
        DEFAULT_AGENT_MEMORY_MANIFEST_K, DEFAULT_AGENT_MEMORY_MAX_ENTRIES,
        MAX_AGENT_MEMORY_MANIFEST_K, MAX_AGENT_MEMORY_MAX_ENTRIES,
    };
    let mut write = json!({
        "identity":identity_argument(),"realm":string(),"title":string(),"body":string(),"tags":strings(),
        "review_by_ms":{"type":["integer","null"],"minimum":0,"description":"Epoch milliseconds. Omit to keep the current time, or send null to clear it."},
    });
    let shared = json!({"oneOf":[
        object(json!({"kind":choices(&["mob"]),"key":text("The team ID.")}),&["kind","key"]),
        object(json!({"kind":choices(&["realm"])}),&["kind"]),
    ]});
    let mut tools = vec![
        entry(
            "meta_list_memories",
            "meta/memory/panel/records",
            &[MemoryRead],
            "Browse visible memories by realm, scope, agent and status. Pass next_cursor as cursor.",
            json!({"scope":choices(&["identity","mob","operator","realm"]),"scope_key":string(),"identity":identity_argument(),
                "realm":string(),"status":string(),"limit":limit(),"cursor":string()}),
            &[],
        ),
        entry(
            "meta_get_memory",
            "meta/memory/panel/record",
            &[MemoryRead],
            "Read one visible memory and its metadata.",
            json!({"realm":string(),"memory_id":string()}),
            &["memory_id"],
        ),
        entry(
            "meta_memory_overview",
            "meta/memory/panel/overview",
            &[MemoryRead],
            "Read memory totals and health by realm.",
            json!({"realm":string()}),
            &[],
        ),
        entry(
            "meta_quarantined_memories",
            "meta/memory/panel/quarantine",
            &[MemoryRead, ApprovalsRead],
            "Review quarantined memories and their current content hashes before deciding.",
            json!({"realm":string(),"limit":limit()}),
            &[],
        ),
        entry(
            "meta_recall_memory",
            "meta/agent_memory/recall",
            &[MemoryRead],
            "Recall an agent's memories by selection strategy or relevant text. Set record_id for a single record instead of a search.",
            json!({"identity":identity_argument(),"realm":string(),"selection":choices(&["always","contextual"]),
                "record_id":string(),"query_text":string(),"query_terms":strings(),
                "max_entries":{"type":"integer","minimum":1,"maximum":MAX_AGENT_MEMORY_MAX_ENTRIES,"default":DEFAULT_AGENT_MEMORY_MAX_ENTRIES}}),
            &["identity"],
        ),
        entry(
            "meta_memory_manifest",
            "meta/agent_memory/manifest",
            &[MemoryRead],
            "Page through an agent's memory manifest. Set k only for the working set. Pass next_cursor as cursor without changing the tier or k.",
            json!({"identity":identity_argument(),"realm":string(),"tier":choices(&["working_set","full"]),
                "k":{"type":"integer","minimum":1,"maximum":MAX_AGENT_MEMORY_MANIFEST_K,"description":format!("Working set size, defaults to {DEFAULT_AGENT_MEMORY_MANIFEST_K}. Omit for a full manifest.")}}),
            &["identity"],
        ),
        entry(
            "meta_remember",
            "meta/agent_memory/remember",
            &[MemoryWrite],
            "Record a memory for an agent as the issuing person.",
            write.clone(),
            &["identity", "title", "body"],
        ),
        entry(
            "meta_forget_memory",
            "meta/agent_memory/forget",
            &[MemoryWrite],
            "Tombstone a memory in the named agent's own scope. Provide memory_id or record_id.",
            json!({"identity":identity_argument(),"realm":string(),"memory_id":string(),"record_id":string()}),
            &["identity"],
        ),
        entry(
            "meta_forget_shared_memory",
            "meta/agent_memory/forget_in_scope",
            &[MemoryWrite],
            "Tombstone a shared team or realm memory.",
            json!({"scope":shared,"realm":string(),"memory_id":string()}),
            &["scope", "memory_id"],
        ),
        entry(
            "meta_purge_memory",
            "meta/agent_memory/purge",
            &[MemoryWrite],
            "Permanently erase a memory and its associated history. Supply either identity or a shared scope.",
            json!({"scope":shared,"identity":identity_argument(),"realm":string(),"memory_id":string()}),
            &["memory_id"],
        ),
    ];
    write["record_id"] = string();
    write["memory_id"] = string();
    tools.push(entry(
        "meta_update_memory",
        "meta/agent_memory/update",
        &[MemoryWrite],
        "Supersede an agent's memory with new content. Identify it by memory_id or record_id.",
        write,
        &["identity", "title", "body"],
    ));
    for (name, method, description) in [
        (
            "meta_memory_dreams",
            "meta/memory/panel/dreams",
            "Read recent memory consolidation results.",
        ),
        (
            "meta_memory_dream_runs",
            "meta/memory/panel/dream_runs",
            "Inspect recent consolidation runs and their outcomes.",
        ),
        (
            "meta_memory_verdicts",
            "meta/memory/panel/audit_verdicts",
            "Read recent memory audit verdicts.",
        ),
        (
            "meta_memory_proposals",
            "meta/memory/panel/proposals",
            "Inspect recent memory proposals.",
        ),
        (
            "meta_memory_injections",
            "meta/memory/panel/injections",
            "Inspect memories injected into recent turns.",
        ),
        (
            "meta_memory_harvests",
            "meta/memory/panel/harvests",
            "Inspect recent automatic memory collection.",
        ),
    ] {
        tools.push(entry(
            name,
            method,
            &[MemoryRead],
            description,
            json!({"realm":string(),"limit":limit()}),
            &[],
        ));
    }
    tools
}
