//! Stable public result fields for each named tool. Keep these schemas
//! compact for discovery. The domain can add details without a protocol change.
use std::sync::Arc;

use rmcp::model::JsonObject;
use serde_json::{Value, json};

use super::page::list_field;

fn result_schema(method: &str) -> Value {
    if let Some(tool) = crate::approval_operations::tool(method) {
        return tool.result();
    }
    let list = || json!({"type":"array","items":{"type":"object"}});
    let string = || json!({"type":"string"});
    let cursor = || json!({"type":["string","null"]});
    let number = || json!({"type":["integer","null"]});
    let object = || json!({"type":"object"});
    let boolean = || json!({"type":"boolean"});
    let strings = || json!({"type":"array","items":string()});
    let item = || {
        json!({"type":"object","properties":{
            "id":string(),"title":string(),"status":string(),"revision":number(),
            "wait_note":{"type":"object","properties":{"reason":string(),"resume_when":string()}},
            "operational":{"type":"object","properties":{
                "state":string(),"claim":string(),"ready":boolean(),"waiting_on":list(),
                "dispositions":list()
            }}
        }})
    };
    let binding = || {
        json!({"type":"object","properties":{
            "binding_id":string(),"work_ref":object(),"target":object(),
            "machine_state":{"type":"object","properties":{"revision":number()}}
        }})
    };
    let order = || {
        json!({"id":string(),"version":number(),"kind":string(),
        "state":string(),"offerer":object(),"acceptor":object(),"subject":object()})
    };
    if let Some(field) = list_field(method) {
        let mut properties = json!({
            (field):list(),"next_cursor":cursor(),"total":{"type":"integer"}
        });
        if field == "identities" {
            properties[field]["items"]["properties"] = json!({
                "identity":string(),"display_name":string(),"health":string(),"addressable":boolean(),
                "runtime_key":string(),"runtime_member_id":string(),"member_id":cursor(),
                "topology_peers":strings(),"topology_peer_count":number(),"labels":object()
            });
        } else if field == "peers" {
            properties["identity"] = object();
            properties[field] = strings();
        } else if field == "diagnosis" {
            properties["state_dir"] = string();
            properties["storage"] = json!({"type":["object","null"]});
            properties[field] = json!({"type":"object","properties":{
                "findings":list(),"inventory":list()
            }});
        } else if field == "queued" {
            let part = json!({"type":"object","properties":{
                "state":string(),"cause":string(),"value":list()
            }});
            for key in ["running", "waiting", "queued", "delivered", "ended"] {
                properties[key] = part.clone();
            }
            properties["senders"] = list();
            properties["mob_id"] = string();
            properties["agent_identity"] = string();
            properties["completeness"] = string();
        } else if field == "schedules" {
            properties["other_schedules"] = list();
        } else if field == "attention" {
            properties[field]["items"] = binding();
        } else if field == "nodes" {
            properties["edges"] = list();
            properties["revision"] = json!({"type":"integer"});
            properties["policy"] = object();
        }
        return json!({"type":"object","properties":properties,"required":[field]});
    }
    let properties = match method {
        "meta/console/query_timeline" => json!({
            "frames":{"type":"array","items":{"type":"object","properties":{
                "kind":string(),"cursor":string(),"interaction_id":cursor(),"payload":{}
            }}},
            "next_cursor":cursor(),"latest_cursor":cursor()
        }),
        "meta/console/whoami" => json!({
            "actor":object(),"posture":string(),"can_administer":boolean(),"approver_ids":strings(),
            "token_id":string(),"token_expires_at":number(),"token_permissions":strings()
        }),
        "meta/console/attention/dismiss" => json!({"item_id":string(),"dismissed":boolean()}),
        super::SEND_METHOD | "meta/console/recover_send" => json!({
            "interaction_id":string(),"identity":string(),"input_frame_id":string(),
            "conversation_id":cursor(),"session_id":cursor(),"cursor":string(),"status":string()
        }),
        "meta/stop_member_run" => json!({"member_id":string(),"receipt":object()}),
        "meta/fork_member" => json!({"agent_identity":string(),"session_id":string(),
            "side_chat_of":string(),"source_member_id":string(),"source_session_id":cursor()}),
        "meta/mobs/standing" => json!({"mob_id":string(),"standing":string()}),
        "meta/get_member" => json!({"agent_identity":string(),"labels":object()}),
        "meta/member_health" => json!({"identity":string(),"member_id":cursor(),
            "session_id":cursor(),"materialization_in_flight":boolean()}),
        "meta/reload_member" => {
            json!({"reloaded":boolean(),"session_id":cursor(),"generation":number()})
        }
        "meta/reset" | "meta/respawn" => json!({"identity":string(),"agent_runtime_id":cursor(),
            "session_id":cursor(),"generation":number()}),
        "meta/retire" => json!({"identity":string()}),
        "meta/identity/warm" | "meta/identity/resolved_tools" => {
            json!({"identity":string(),"session_id":string(),"tools":strings()})
        }
        "meta/identity/routing_status" => json!({"identity":string(),"session_id":string(),
            "baseline_model":string(),"effective_model":string()}),
        "meta/identity/create"
        | "meta/identity/adopt"
        | "meta/identity/update"
        | "meta/identity/remove"
        | "meta/identity/archive"
        | "meta/identity/unarchive"
        | "meta/identity/operation"
        | "meta/identity/withdraw" => json!({
            "outcome":string(),"operation_id":string(),"agents":list(),
            "decision_id":string(),"deadline_ms":number(),"retryable":boolean()
        }),
        "meta/identity/changes_hold" => json!({"held":boolean()}),
        "meta/identity/tools" => json!({"profile":string(),"spec_digest":cursor(),
            "spec_revision":number(),"access_configured":boolean(),"units":list()}),
        "meta/identity/plan" => json!({"outcome":string(),"approver_id":cursor(),
            "timeout_ms":number(),"request_digest":string(),"subject_digest":string()}),
        "meta/identity/directory" => json!({"profiles":list(),"peers":list(),"next":cursor()}),
        "meta/identity/list" => json!({"agents":list(),"next":cursor()}),
        "meta/identity/get" => {
            json!({"name":string(),"display_name":cursor(),"spec_digest":string(),"profile":string(),
                "model":string(),"model_override":string(),"profile_model":string(),"model_choices":strings(),
                "build_release_owed":boolean()})
        }
        "meta/access/get" => json!({"config":object(),"revision":number()}),
        "meta/access/status" => json!({"available":boolean(),"enabled":boolean(),
            "revision":number(),"subject":cursor(),"groups":strings(),"is_admin":boolean(),"can_administer":boolean()}),
        "meta/access/preview" => json!({"subject":cursor(),"action":string(),"identity":cursor(),
            "allowed":boolean(),"groups":strings(),"is_admin":boolean()}),
        "meta/status" => {
            json!({"running":{"type":"boolean"},"storage":object(),"loaded_modules":{"type":"array"}})
        }
        "meta/blob/upload" => {
            json!({"media_type":string(),"blob_id":string(),"content_block":object()})
        }
        "meta/blob/get" => json!({"data":string(),"next_offset":number()}),
        "meta/decisions/list" => {
            json!({"decisions":list(),"statuses":list(),"next_after":cursor()})
        }
        "meta/decisions/rendering" => json!({"rendering":string()}),
        "meta/decisions/get" | "meta/decisions/withdraw" => {
            json!({"decision":object(),"status":object()})
        }
        "meta/schedule/create"
        | "meta/schedule/update"
        | "meta/schedule/resume"
        | "meta/schedule/pause"
        | "meta/schedule/delete" => {
            json!({"schedule_id":string(),"revision":number(),"phase":string()})
        }
        "meta/delivery/history" => json!({"deliveries":list()}),
        "meta/topology/plan" => {
            json!({"authority":string(),"base_revision":number(),"operations":list()})
        }
        "meta/topology/apply" => json!({"operation_id":string(),"revision":number(),
            "base_revision":number(),"results":list(),"status":string()}),
        "meta/topology/operation/get" => {
            json!({"operation_id":string(),"status":string(),"updated_at":string()})
        }
        "meta/console/audit" | "meta/topology/audit/query" => {
            json!({"records":list(),"next_after_seq":number(),"has_more":{"type":"boolean"}})
        }
        "meta/workgraph/list" | "meta/workgraph/snapshot" | "meta/workgraph/ready" => json!({
            "items":{"type":"array","items":item()},"edges":list(),"attention":{"type":"array","items":binding()},
            "total_items":number(),"truncated":{"type":"boolean"},
            "next_cursor":cursor(),"anchor_event_seq":number(),"changed_since_anchor":{"type":"boolean"},
            "operational":boolean(),"supports_wait_note":boolean(),"supports_disposition":boolean()
        }),
        "meta/workgraph/dispose" => json!({
            "realm_id":string(),"namespace":string(),"actor":object(),"at":string(),
            "key":string(),"action":string(),"reason":string(),"items":list(),"retained":object()
        }),
        "meta/workgraph/events" | "meta/mob_events/query" => {
            json!({"events":list(),"next_after_seq":number()})
        }
        "meta/workgraph/orders/list" | "meta/workgraph/orders/pending" => {
            json!({"orders":{"type":"array","items":{"type":"object","properties":order()}},"next_cursor":cursor()})
        }
        "meta/workgraph/orders/get" => order(),
        "meta/workgraph/orders/offer"
        | "meta/workgraph/orders/accept"
        | "meta/workgraph/orders/decline"
        | "meta/workgraph/orders/withdraw"
        | "meta/workgraph/orders/close"
        | "meta/workgraph/orders/sever" => {
            json!({"outcome":string(),"receipt":{"type":"object","properties":{
                "order_id":string(),"order_version":number(),"state":string()
            }}})
        }
        "meta/workgraph/link" => json!({"edge":object()}),
        "meta/workgraph/facts" => json!({"facts":list(),"next_after_seq":number()}),
        "meta/workgraph/attention/pause" | "meta/workgraph/attention/resume" => {
            json!({"attention":binding()})
        }
        "meta/workgraph/attention/reassign" => {
            json!({"previous":binding(),"attention":binding()})
        }
        "meta/workgraph/goal/create"
        | "meta/workgraph/goal/status"
        | "meta/workgraph/goal/confirm"
        | "meta/workgraph/goal/request_close" => json!({"item":item(),"attention":binding()}),
        "meta/memory/panel/records" | "meta/memory/panel/quarantine" => {
            json!({"records":list(),"next_cursor":cursor()})
        }
        "meta/agent_memory/recall" => json!({"records":list()}),
        "meta/agent_memory/remember" | "meta/agent_memory/update" => {
            json!({"memory_id":string(),"record_id":cursor()})
        }
        "meta/agent_memory/forget" | "meta/agent_memory/forget_in_scope" => {
            json!({"memory_id":string(),"record_id":cursor(),"deleted":boolean()})
        }
        "meta/agent_memory/purge" => {
            json!({"memory_id":string(),"purged":boolean(),"purged_ids":strings()})
        }
        "meta/memory/quarantine/decide" => json!({"outcome":string(),"realm":string()}),
        "meta/memory/panel/record" => {
            json!({"realm":string(),"record":object(),"chain":list(),"injections":list()})
        }
        "meta/memory/panel/overview" => json!({"realms":{"type":"array"},"floors":object()}),
        "meta/memory/panel/dreams" | "meta/memory/panel/dream_runs" => json!({"runs":list()}),
        "meta/memory/panel/audit_verdicts" => json!({"verdicts":list()}),
        "meta/memory/panel/proposals" => json!({"proposals":list()}),
        "meta/memory/panel/injections" => json!({"injections":list()}),
        "meta/memory/panel/harvests" => json!({"harvests":list()}),
        "meta/workgraph/create"
        | "meta/workgraph/get"
        | "meta/workgraph/update"
        | "meta/workgraph/claim"
        | "meta/workgraph/release"
        | "meta/workgraph/block"
        | "meta/workgraph/unblock"
        | "meta/workgraph/close"
        | "meta/workgraph/evidence/add"
        | "meta/workgraph/policy/escalate" => json!({"item":item()}),
        _ => return json!({"description":format!("Console result for {method}.")}),
    };
    json!({"type":"object","properties":properties})
}

pub(super) fn output_schema(method: &str) -> Arc<JsonObject> {
    let result = result_schema(method);
    let mut schema = JsonObject::new();
    schema.insert("type".to_string(), json!("object"));
    schema.insert("properties".to_string(), json!({
        "result":result,
        "error":{"type":"object","properties":{"code":{"type":"integer"},"message":{"type":"string"},"data":{}},"required":["code","message"]}
    }));
    schema.insert(
        "oneOf".to_string(),
        json!([{"required":["result"]},{"required":["error"]}]),
    );
    Arc::new(schema)
}
