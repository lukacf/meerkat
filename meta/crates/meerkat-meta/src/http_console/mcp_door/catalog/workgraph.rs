//! Reuse Core's item and order schemas. The Console supplies the actor,
//! realm and authority projections and uses its own admission key and
//! member spelling. Only explicitly mapped tools cross this boundary.

use super::*;

const READ: &[Permission] = &[WorkgraphRead];
const WRITE: &[Permission] = &[WorkgraphWrite];

// Borrow Core's validators only for inputs that this adapter delegates.
// In particular, adding a new Core parameter must not make it an argument
// on an already issued credential. Required inputs are named at each call
// site. The Console supplies the actor, realm and admission keys.
fn delegated_fields(core: &[Value], tool: &str, required: &[&str]) -> Value {
    let optional: &[&str] = match tool {
        "workgraph_snapshot" | "workgraph_list" => &[
            "all_namespaces",
            "cursor",
            "include_terminal",
            "labels",
            "statuses",
        ],
        "workgraph_ready" => &["cursor", "labels"],
        "workgraph_create" => &[
            "cancelled_child_join_policy",
            "description",
            "due_at",
            "evidence_refs",
            "external_refs",
            "failed_child_join_policy",
            "finish_by",
            "labels",
            "not_before",
            "priority",
            "snoozed_until",
            "status",
        ],
        "workgraph_update" => &[
            "description",
            "due_at",
            "external_refs",
            "finish_by",
            "labels",
            "not_before",
            "priority",
            "snoozed_until",
            "title",
        ],
        "workgraph_claim" => &["lease_seconds"],
        "workgraph_close" => &["status"],
        "workgraph_order_offer" => &["parent", "supersedes", "terms"],
        "workgraph_order_withdraw" | "workgraph_order_sever" => &["reason"],
        "workgraph_order_close" => &["evidence_ids", "reason", "result"],
        "workgraph_order_list" => &[
            "acceptor",
            "counterpart_order",
            "cursor",
            "exchange",
            "item_id",
            "mine",
            "offerer",
            "parent_item_id",
            "states",
        ],
        "workgraph_order_pending" => &["cursor"],
        _ => &[],
    };
    let mut fields = core_fields(core, tool);
    if let Some(fields) = fields.as_object_mut() {
        fields.retain(|name, _| {
            let key = name.as_str();
            key == "namespace" || required.contains(&key) || optional.contains(&key)
        });
    }
    fields
}

fn wait_note() -> Value {
    let field = json!({"type":"string","minLength":1,"maxLength":512});
    object(
        json!({"reason":field,"resume_when":field}),
        &["reason", "resume_when"],
    )
}

fn dispose_work() -> DoorTool {
    let pin = object(
        json!({"id":string(),"expected_revision":{"type":"integer","minimum":1}}),
        &["id", "expected_revision"],
    );
    entry(
        "meta_dispose_work",
        "meta/workgraph/dispose",
        &[WorkgraphRead, WorkgraphWrite],
        "Review 1–32 distinct items from one namespace in meta_work_snapshot. Cancel them, supersede them with a retained item, or consolidate by linking without cancelling. Supply a separate retained pin only for supersede and consolidate. Retry with the identical key, ordered pins and reason.",
        json!({
            "namespace":string(),"key":request_id(),
            "action":choices(&["cancel","supersede","consolidate"]),
            "items":{"type":"array","minItems":1,"maxItems":32,"items":pin},
            "retained":pin,
            "reason":{"type":"string","minLength":1,"maxLength":512,
                "description":"Single line of at most 512 UTF-8 bytes."}
        }),
        &["key", "action", "items", "reason"],
    )
}

fn item_tools() -> Vec<DoorTool> {
    let mut core = meerkat::workgraph_tools_list();
    core.push(meerkat::WorkGraphHostedToolContract::Unblock.definition());
    let policy = core_fields(&core, "workgraph_policy_escalate")["completion_policy"].clone();
    let owner = core_fields(&core, "workgraph_attention_reassign")["target"].clone();
    let target = json!({"oneOf":[
        object(json!({"kind":choices(&["identity"]),"identity":identity_argument()}),&["kind","identity"]),
        owner,
    ]});
    let revision = &["id", "expected_revision"][..];
    let binding = &["binding_id", "expected_revision"][..];
    let mut tools = Vec::new();
    for (core_name, name, method, scopes, description, required) in [
        (
            "workgraph_snapshot",
            "meta_work_snapshot",
            "meta/workgraph/snapshot",
            READ,
            "Read graph items, links and the event watermark. See item.operational for execution, waits and reviewed group changes. Pass next_cursor as cursor.",
            &[][..],
        ),
        (
            "workgraph_list",
            "meta_list_work",
            "meta/workgraph/list",
            READ,
            "Filter visible items by label or status. Pass next_cursor as cursor.",
            &[],
        ),
        (
            "workgraph_get",
            "meta_get_work",
            "meta/workgraph/get",
            READ,
            "Look up one item's details, evidence and revision.",
            &["id"],
        ),
        (
            "workgraph_ready",
            "meta_ready_work",
            "meta/workgraph/ready",
            READ,
            "Find actionable work in priority order. Pass next_cursor as cursor.",
            &[],
        ),
        (
            "workgraph_events",
            "meta_work_events",
            "meta/workgraph/events",
            READ,
            "Follow graph changes from after_seq, starting at a snapshot's watermark.",
            &[],
        ),
        (
            "workgraph_create",
            "meta_create_work",
            "meta/workgraph/create",
            WRITE,
            "Create a work item. Use meta_link_work for dependencies or meta_offer_order to assign work.",
            &["title"],
        ),
        (
            "workgraph_update",
            "meta_update_work",
            "meta/workgraph/update",
            WRITE,
            "Edit work against the revision read. Set or clear wait_note when supported by the snapshot. Refresh on conflict.",
            revision,
        ),
        (
            "workgraph_claim",
            "meta_claim_work",
            "meta/workgraph/claim",
            WRITE,
            "Claim a ready item as the caller, optionally for a fixed lease. For a manual hold that has ended, use meta_unblock_work first.",
            revision,
        ),
        (
            "workgraph_release",
            "meta_release_work",
            "meta/workgraph/release",
            WRITE,
            "Release an item you hold.",
            revision,
        ),
        (
            "workgraph_block",
            "meta_block_work",
            "meta/workgraph/block",
            WRITE,
            "Mark an item blocked and drop its claim. Optionally add a wait_note. Use meta_unblock_work to reopen it.",
            revision,
        ),
        (
            "workgraph_unblock",
            "meta_unblock_work",
            "meta/workgraph/unblock",
            WRITE,
            "Reopen a manually blocked item without claiming it. Check meta_ready_work before claiming. Dependencies and time limits still apply.",
            revision,
        ),
        (
            "workgraph_close",
            "meta_close_work",
            "meta/workgraph/close",
            WRITE,
            "Complete, cancel or fail work subject to its completion policy.",
            revision,
        ),
        (
            "workgraph_link",
            "meta_link_work",
            "meta/workgraph/link",
            WRITE,
            "Link work items. A blocks relationship makes to_id depend on from_id.",
            &["kind", "from_id", "to_id"],
        ),
        (
            "workgraph_add_evidence",
            "meta_add_work_evidence",
            "meta/workgraph/evidence/add",
            WRITE,
            "Attach evidence to work at its current revision.",
            &["id", "expected_revision", "evidence"],
        ),
        (
            "workgraph_policy_escalate",
            "meta_escalate_work_policy",
            "meta/workgraph/policy/escalate",
            WRITE,
            "Strengthen completion requirements under a live attention binding. Use item.revision as expected_revision.",
            &["binding_id", "id", "expected_revision", "completion_policy"],
        ),
        (
            "workgraph_attention_reassign",
            "meta_reassign_goal",
            "meta/workgraph/attention/reassign",
            WRITE,
            "Move a coordinate-mode goal to a new target. Use attention.machine_state.revision as expected_revision. Continue with the new attention.binding_id.",
            &["binding_id", "expected_revision", "target"],
        ),
        (
            "workgraph_create",
            "meta_create_goal",
            "meta/workgraph/goal/create",
            WRITE,
            "Create work with a goal and target. For an agent, use target kind identity and its name. Choose mode coordinate to allow reassignment. The default is pursue.",
            &["title", "target"],
        ),
    ] {
        let mut fields = delegated_fields(&core, core_name, required);
        match core_name {
            "workgraph_get" => fields = json!({"id":string(),"namespace":string()}),
            "workgraph_events" => {
                fields =
                    json!({"after_seq":integer(),"namespace":string(),"all_namespaces":boolean()});
            }
            "workgraph_create" => fields["completion_policy"] = policy.clone(),
            "workgraph_update" => {
                fields["completion_policy"] = policy.clone();
                fields["wait_note"] = json!({"oneOf":[
                    object(json!({"op":choices(&["set"]),"value":wait_note()}), &["op","value"]),
                    object(json!({"op":choices(&["clear"])}), &["op"])
                ]});
            }
            "workgraph_block" => fields["wait_note"] = wait_note(),
            "workgraph_attention_reassign" => fields["target"] = target.clone(),
            "workgraph_policy_escalate" => fields["binding_id"] = string(),
            _ => {}
        }
        if method == "meta/workgraph/goal/create" {
            fields["mode"] = choices(&[
                "pursue",
                "coordinate",
                "review",
                "falsify",
                "judge",
                "observe",
            ]);
            fields["target"] = target.clone();
        }
        tools.push(entry(name, method, scopes, description, fields, required));
    }
    tools.push(dispose_work());
    let mut change =
        json!({"binding_id":string(),"namespace":string(),"expected_revision":integer()});
    tools.push(entry(
        "meta_resume_goal",
        "meta/workgraph/attention/resume",
        WRITE,
        "Resume a paused goal. Use attention.machine_state.revision as expected_revision.",
        change.clone(),
        binding,
    ));
    change["until"] = json!({"type":"string","format":"date-time"});
    tools.push(entry(
        "meta_pause_goal",
        "meta/workgraph/attention/pause",
        WRITE,
        "Pause a goal, optionally until a timestamp. Use attention.machine_state.revision as expected_revision.",
        change,
        binding,
    ));
    tools.extend([
        entry("meta_work_facts","meta/workgraph/facts",READ,
            "Read projected facts in the default namespace. Pass next_after_seq as after_seq.",
            json!({"after_seq":integer(),"limit":limit()}),&[]),
        entry("meta_list_goals","meta/workgraph/attention/list",READ,
            "List goal bindings by namespace, lowered target or status.",
            json!({"namespace":string(),
                "target":{"type":"object","properties":{"kind":choices(&["session","lowered_owner"]),"session_id":string(),"owner_key":{"type":"object"}},"required":["kind"]},
                "status":object(json!({"state":choices(&["active","paused","superseded","stopped"]),"until":string()}),&["state"])}),&[]),
        entry("meta_goal_status","meta/workgraph/goal/status",READ,
            "Read a goal. Use item.revision for confirmation or closure and attention.machine_state.revision for pause, resume or reassignment.",
            json!({"binding_id":string(),"namespace":string()}),&["binding_id"]),
        entry("meta_request_goal_close","meta/workgraph/goal/request_close",WRITE,
            "Request closure against the work item's revision. Confirmation may still be required.",
            json!({"binding_id":string(),"namespace":string(),"expected_revision":integer(),"status":choices(&["completed","cancelled","failed"])}),binding),
    ]);
    tools
}

fn order_tools() -> Vec<DoorTool> {
    let core = meerkat::work_order_tools_list();
    let mut tools = vec![entry(
        "meta_order_exchanges",
        "meta/workgraph/orders/pairs",
        READ,
        "Read the work exchanges the gateway follows for this caller.",
        json!({}),
        &[],
    )];
    let action = &["order_id", "expected_version", "operation_key"][..];
    for (core_name, name, method, scopes, description, required) in [
        (
            "workgraph_order_offer",
            "meta_offer_order",
            "meta/workgraph/orders/offer",
            WRITE,
            "Assign new work with subject.proposed, or transfer work you hold with subject.item. Read receipt.order_id and receipt.order_version. Acceptance commits the assignment.",
            &["kind", "acceptor", "subject", "operation_key"][..],
        ),
        (
            "workgraph_order_accept",
            "meta_accept_order",
            "meta/workgraph/orders/accept",
            WRITE,
            "Accept an offer to you and take its claim.",
            action,
        ),
        (
            "workgraph_order_decline",
            "meta_decline_order",
            "meta/workgraph/orders/decline",
            WRITE,
            "Decline an offer to you with a reason.",
            &["order_id", "expected_version", "operation_key", "reason"],
        ),
        (
            "workgraph_order_withdraw",
            "meta_withdraw_order",
            "meta/workgraph/orders/withdraw",
            WRITE,
            "Withdraw an undecided offer you made.",
            action,
        ),
        (
            "workgraph_order_close",
            "meta_close_order",
            "meta/workgraph/orders/close",
            WRITE,
            "Close work you accepted. Completion requires current evidence IDs on the item.",
            &["order_id", "expected_version", "operation_key", "outcome"],
        ),
        (
            "workgraph_order_sever",
            "meta_sever_order",
            "meta/workgraph/orders/sever",
            WRITE,
            "Sever an accepted order you offered when the holder has gone.",
            action,
        ),
        (
            "workgraph_order_get",
            "meta_get_order",
            "meta/workgraph/orders/get",
            READ,
            "Read an order and its current version. An exchange may be named to check delivery.",
            &["order_id"],
        ),
        (
            "workgraph_order_list",
            "meta_list_orders",
            "meta/workgraph/orders/list",
            READ,
            "Filter work orders. Defaults to your own. Pass next_cursor as cursor.",
            &[],
        ),
        (
            "workgraph_order_pending",
            "meta_pending_orders",
            "meta/workgraph/orders/pending",
            READ,
            "List outstanding offers by role. Use acceptor for incoming work, offerer for outgoing.",
            &[],
        ),
    ] {
        let mut fields = delegated_fields(&core, core_name, required);
        if scopes == WRITE {
            fields["operation_key"] = request_id();
        }
        match core_name {
            "workgraph_order_get" => fields["exchange"] = string(),
            "workgraph_order_list" => {
                fields["all"] =
                    json!({"type":"boolean","description":"Operator only. Read across parties."});
            }
            "workgraph_order_pending" => fields["role"] = choices(&["acceptor", "offerer"]),
            "workgraph_order_offer" => {
                let key = fields["acceptor"]["properties"]["key"].clone();
                fields["acceptor"] = json!({"oneOf":[
                    object(json!({"kind":choices(&["member"]),"member":identity_argument()}), &["kind","member"]),
                    object(json!({"kind":choices(&["local"]),"key":key}), &["kind","key"])
                ]});
            }
            _ => {}
        }
        tools.push(entry(name, method, scopes, description, fields, required));
    }
    tools
}

pub(super) fn tools() -> Vec<DoorTool> {
    let mut tools = item_tools();
    tools.extend(order_tools());
    tools
}
