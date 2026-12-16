//! Native RPC cursors pass through untouched. The few Console reads that
//! return whole lists are sliced *after* visibility filtering, so totals
//! and search results never count a row hidden from this caller.
use std::sync::Arc;

use rmcp::ErrorData;
use rmcp::model::{JsonObject, ListToolsResult};
use serde_json::{Value, json};

use super::DoorTool;

const TOOL_PAGE: usize = 20;
const DEFAULT_ROWS: usize = 25;
const MAX_ROWS: usize = 100;
const ROSTER: &str = "meta/console/list_identities";
const TOPOLOGY: &str = "meta/topology/query";

/// Keep only diagnostic fields. In particular, even an idempotency key
/// can be chosen by the author of the underlying message. Fail closed
/// on an unexpected wire shape or new free-form fields.
pub(super) fn delivery_metadata(result: &mut Value) -> Result<(), ErrorData> {
    let unexpected = || ErrorData::internal_error("Unexpected delivery history response", None);
    let rows = result
        .get_mut("deliveries")
        .and_then(Value::as_array_mut)
        .ok_or_else(unexpected)?;
    for row in rows.iter_mut() {
        row.as_object_mut()
            .ok_or_else(unexpected)?
            .retain(|key, _| {
                matches!(
                    key.as_str(),
                    "delivery_id"
                        | "route_id"
                        | "mob_id"
                        | "recipient"
                        | "sink"
                        | "target_module"
                        | "status"
                        | "attempts"
                        | "first_attempt_ms"
                        | "final_attempt_ms"
                        | "sink_adapter"
                )
            });
    }
    let deliveries = std::mem::take(rows);
    *result = json!({"deliveries":deliveries});
    Ok(())
}

pub(super) fn tools(
    tools: &[&DoorTool],
    cursor: Option<String>,
) -> Result<ListToolsResult, ErrorData> {
    let start = match cursor {
        None => 0,
        Some(next) => tools
            .iter()
            .position(|tool| tool.descriptor.name == next)
            .ok_or_else(|| {
                ErrorData::invalid_params(
                    "Tool cursor no longer available. Restart tools/list.",
                    None,
                )
            })?,
    };
    let mut result = ListToolsResult::with_all_items(
        tools[start..]
            .iter()
            .take(TOOL_PAGE)
            .map(|tool| tool.descriptor.clone())
            .collect(),
    );
    result.next_cursor = tools
        .get(start + TOOL_PAGE)
        .map(|tool| tool.descriptor.name.to_string());
    Ok(result)
}

fn list_field(method: &str) -> Option<&'static str> {
    match method {
        ROSTER => Some("identities"),
        TOPOLOGY => Some("nodes"),
        "meta/agent_memory/manifest" => Some("records"),
        "meta/mobs/list" => Some("mobs"),
        "meta/schedule/list" => Some("schedules"),
        "meta/workgraph/orders/pairs" => Some("pairs"),
        "meta/list_members" | "meta/find_members" | "meta/mob_status" => Some("members"),
        "meta/routing/routes/list" => Some("routes"),
        "meta/workgraph/attention/list" => Some("attention"),
        "meta/gating/pending" => Some("pending"),
        "meta/gating/questions" => Some("question_sets"),
        "meta/gating/alerts" => Some("alerts"),
        "meta/console/attention" => Some("items"),
        _ => None,
    }
}

fn bounded(method: &str) -> bool {
    matches!(
        method,
        "meta/console/query_timeline"
            | "meta/workgraph/list"
            | "meta/workgraph/ready"
            | "meta/workgraph/facts"
            | "meta/workgraph/events"
            | "meta/workgraph/snapshot"
            | "meta/workgraph/orders/list"
            | "meta/workgraph/orders/pending"
            | "meta/mob_events/query"
            | "meta/gating/audit"
            | "meta/console/audit"
            | "meta/decisions/list"
            | "meta/topology/audit/query"
            | "meta/delivery/history"
            | "meta/memory/panel/records"
            | "meta/memory/panel/quarantine"
            | "meta/memory/panel/dreams"
            | "meta/memory/panel/dream_runs"
            | "meta/memory/panel/audit_verdicts"
            | "meta/memory/panel/proposals"
            | "meta/memory/panel/injections"
            | "meta/memory/panel/harvests"
    )
}

pub(super) fn describe(method: &str, properties: &mut Value) {
    if list_field(method).is_some() || bounded(method) {
        properties["limit"] =
            json!({"type":"integer","minimum":1,"maximum":MAX_ROWS,"default":DEFAULT_ROWS});
    }
    if list_field(method).is_some() {
        properties["cursor"] = json!({"type":"string","description":"The last page's next_cursor. Keep filters unchanged."});
    }
    if matches!(method, ROSTER | "meta/list_members") {
        properties["query"] = json!({"type":"string","maxLength":160,"description":"Case-insensitive substring in identity, display name, runtime, member, health or labels."});
    }
    if method == ROSTER {
        properties["addressable"] = json!({"type":"boolean"});
    }
}

// These are projections of the public, stable fields, deliberately open
// to additional details from the domain. Lists and continuation fields
// tell clients how to page without teaching them the Console RPC wire.
fn result_schema(method: &str) -> Value {
    let list = || json!({"type":"array","items":{"type":"object"}});
    let string = || json!({"type":"string"});
    let cursor = || json!({"type":["string","null"]});
    let number = || json!({"type":["integer","null"]});
    let object = || json!({"type":"object"});
    if let Some(field) = list_field(method) {
        let mut properties = json!({
            (field):list(),"next_cursor":cursor(),"total":{"type":"integer"}
        });
        if field == "schedules" {
            properties["other_schedules"] = list();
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
        "meta/console/whoami" => json!({"token_permissions":{"type":"array","items":string()}}),
        super::SEND_METHOD => json!({"interaction_id":string(),"identity":string()}),
        "meta/identity/directory" => json!({"profiles":list(),"peers":list(),"next":cursor()}),
        "meta/identity/list" => json!({"agents":list(),"next":cursor()}),
        "meta/identity/get" => {
            json!({"name":string(),"display_name":cursor(),"spec_digest":string(),"profile":string()})
        }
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
        "meta/schedule/create"
        | "meta/schedule/update"
        | "meta/schedule/resume"
        | "meta/schedule/pause"
        | "meta/schedule/delete" => {
            json!({"schedule_id":string(),"revision":number(),"phase":string()})
        }
        "meta/delivery/history" => json!({"deliveries":list()}),
        "meta/gating/audit" => json!({"entries":list(),"next_cursor":cursor()}),
        "meta/gating/decide" => json!({"outcome":string(),"next_pending_id":cursor()}),
        "meta/console/audit" => {
            json!({"records":list(),"next_after_seq":number(),"has_more":{"type":"boolean"}})
        }
        "meta/workgraph/list" | "meta/workgraph/snapshot" | "meta/workgraph/ready" => json!({
            "items":list(),"edges":list(),"attention":list(),"total_items":number(),"truncated":{"type":"boolean"},
            "next_cursor":cursor(),"anchor_event_seq":number(),"changed_since_anchor":{"type":"boolean"}
        }),
        "meta/workgraph/events" | "meta/mob_events/query" => {
            json!({"events":list(),"next_after_seq":number()})
        }
        "meta/workgraph/orders/list" | "meta/workgraph/orders/pending" => {
            json!({"orders":list(),"next_cursor":cursor()})
        }
        "meta/memory/panel/records" | "meta/memory/panel/quarantine" => {
            json!({"records":list(),"next_cursor":cursor()})
        }
        "meta/agent_memory/recall" => json!({"records":list()}),
        "meta/agent_memory/remember" => json!({"memory_id":string(),"record_id":cursor()}),
        "meta/memory/panel/record" => {
            json!({"realm":string(),"record":object(),"chain":list(),"injections":list()})
        }
        "meta/memory/panel/overview" => json!({"realms":{"type":"array"},"floors":object()}),
        "meta/memory/panel/dreams" | "meta/memory/panel/dream_runs" => json!({"runs":list()}),
        "meta/memory/panel/audit_verdicts" => json!({"verdicts":list()}),
        "meta/memory/panel/proposals" => json!({"proposals":list()}),
        "meta/memory/panel/injections" => json!({"injections":list()}),
        "meta/memory/panel/harvests" => json!({"harvests":list()}),
        _ if method.starts_with("meta/workgraph/") => json!({"item":object()}),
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

pub(super) struct Page {
    field: &'static str,
    offset: usize,
    limit: usize,
    query: Option<String>,
    addressable: Option<bool>,
    topology: Option<Topology>,
}

struct Topology {
    revision: Option<u64>,
    identity: Option<String>,
}

impl Topology {
    /// The domain supplies both lists at one revision. Never silently
    /// continue a graph read on a newer set of links.
    fn select(&self, result: &mut Value) -> Result<u64, ErrorData> {
        let unexpected = || ErrorData::internal_error("Unexpected topology response", None);
        let revision = result["revision"].as_u64().ok_or_else(unexpected)?;
        if self.revision.is_some_and(|expected| expected != revision) {
            return Err(ErrorData::invalid_params(
                "Topology changed. Read the first page again.",
                None,
            ));
        }
        let nodes = result["nodes"].as_array_mut().ok_or_else(unexpected)?;
        if let Some(identity) = &self.identity {
            nodes.retain(|node| node["endpoint"]["identity"].as_str() == Some(identity));
        }
        let edges = result["edges"].as_array_mut().ok_or_else(unexpected)?;
        if let Some(identity) = &self.identity {
            edges.retain(|edge| {
                ["a", "b"]
                    .iter()
                    .any(|side| edge["edge"][*side]["identity"].as_str() == Some(identity))
            });
        }
        Ok(revision)
    }
}

impl Page {
    pub(super) fn take(
        method: &str,
        arguments: &mut JsonObject,
        scoped: bool,
    ) -> Result<Option<Self>, ErrorData> {
        // Preserve the unpaged result of existing clients that did not opt
        // in. Named credentials always receive bounded results.
        if !scoped
            && (list_field(method).is_none()
                || !["query", "addressable", "limit", "cursor"]
                    .iter()
                    .any(|key| arguments.contains_key(*key)))
        {
            return Ok(None);
        }
        if list_field(method).is_none() && !bounded(method) {
            return Ok(None);
        }
        let limit = match arguments.remove("limit") {
            None => DEFAULT_ROWS,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1..=MAX_ROWS).contains(n))
                .ok_or_else(|| {
                    ErrorData::invalid_params("limit must be an integer from 1 to 100", None)
                })?,
        };
        let Some(field) = list_field(method) else {
            arguments.insert("limit".into(), json!(limit));
            return Ok(None);
        };
        let mut topology = (method == TOPOLOGY).then(|| Topology {
            identity: arguments
                .remove("identity")
                .and_then(|v| v.as_str().map(str::to_string)),
            revision: None,
        });
        let offset = match arguments.remove("cursor") {
            None => 0,
            Some(value) => value
                .as_str()
                .and_then(|cursor| {
                    if let Some(graph) = &mut topology {
                        let (revision, rest) = cursor.strip_prefix("revision:")?.split_once(':')?;
                        graph.revision = Some(revision.parse().ok()?);
                        Some(rest)
                    } else {
                        Some(cursor)
                    }
                })
                .and_then(|s| s.strip_prefix("offset:"))
                .and_then(|offset| offset.parse().ok())
                .ok_or_else(|| {
                    ErrorData::invalid_params("Invalid cursor. Use the previous next_cursor.", None)
                })?,
        };
        let query = arguments
            .remove("query")
            .map(|v| {
                v.as_str()
                    .filter(|s| s.chars().count() <= 160)
                    .map(|s| s.trim().to_lowercase())
                    .ok_or_else(|| {
                        ErrorData::invalid_params(
                            "query must be text of at most 160 characters",
                            None,
                        )
                    })
            })
            .transpose()?;
        let addressable = arguments
            .remove("addressable")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| ErrorData::invalid_params("addressable must be a boolean", None))
            })
            .transpose()?;
        Ok(Some(Self {
            field,
            offset,
            limit,
            query,
            addressable,
            topology,
        }))
    }

    fn matches(&self, row: &Value) -> bool {
        if self
            .addressable
            .is_some_and(|expected| row["addressable"] != expected)
        {
            return false;
        }
        let Some(query) = self.query.as_ref().filter(|q| !q.is_empty()) else {
            return true;
        };
        let contains = |text: &str| text.to_lowercase().contains(query);
        [
            "identity",
            "agent_identity",
            "display_name",
            "runtime_key",
            "runtime_member_id",
            "member_id",
            "health",
        ]
        .iter()
        .any(|key| row[*key].as_str().is_some_and(contains))
            || row["labels"].as_object().is_some_and(|labels| {
                labels
                    .iter()
                    .any(|(key, value)| contains(key) || value.as_str().is_some_and(contains))
            })
    }

    pub(super) fn apply(&self, result: &mut Value) -> Result<(), ErrorData> {
        let revision = self
            .topology
            .as_ref()
            .map(|graph| graph.select(result))
            .transpose()?;
        if self.field == "members" && result.is_array() {
            *result = json!({"members":result.take()});
        }
        let rows = result
            .get_mut(self.field)
            .and_then(Value::as_array_mut)
            .ok_or_else(|| ErrorData::internal_error("Unexpected Console list response", None))?;
        if matches!(self.field, "identities" | "members") {
            rows.retain(|row| self.matches(row));
            rows.sort_by(|a, b| row_name(a).cmp(&row_name(b)));
        }
        let mut total = rows.len();
        let end = self.offset.saturating_add(self.limit);
        rows.truncate(end);
        rows.drain(..self.offset.min(total));
        // Use a single budget across both schedule ownership buckets or
        // across the nodes and edges of a topology snapshot.
        let second = match self.field {
            "schedules" => Some("other_schedules"),
            "nodes" => Some("edges"),
            _ => None,
        };
        if let Some(second) = second
            && let Some(others) = result.get_mut(second).and_then(Value::as_array_mut)
        {
            let count = others.len();
            others.truncate(end.saturating_sub(total));
            others.drain(..self.offset.saturating_sub(total).min(count));
            total += count;
        }
        result["total"] = json!(total);
        result["next_cursor"] = json!((end < total).then(|| match revision {
            Some(r) => format!("revision:{r}:offset:{end}"),
            None => format!("offset:{end}"),
        }));
        Ok(())
    }
}

fn row_name(row: &Value) -> Option<&str> {
    row["identity"]
        .as_str()
        .or_else(|| row["agent_identity"].as_str())
}
