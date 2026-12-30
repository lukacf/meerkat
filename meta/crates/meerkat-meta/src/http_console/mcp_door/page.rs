//! Native RPC cursors pass through untouched. The few Console reads that
//! return whole lists are sliced *after* visibility filtering, so totals
//! and search results never count a row hidden from this caller.
use rmcp::ErrorData;
use rmcp::model::{JsonObject, ListToolsResult};
use serde_json::{Value, json};

use super::super::row_window::{self, DEFAULT_ROWS, MAX_ROWS};
use super::DoorTool;

const TOOL_PAGE: usize = 20;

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
                    "receipt_contract"
                        | "delivery_id"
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
    access: &super::Access,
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
    // The upload route is optional, even on a host that can send. Check
    // the whole visible catalog, since upload and send may be on different
    // pages. Old credentials continue to discover plain text messages.
    let uploads = tools.iter().any(|tool| tool.method == "meta/blob/upload");
    let mut result = ListToolsResult::with_all_items(
        tools[start..]
            .iter()
            .take(TOOL_PAGE)
            .map(|tool| {
                let mut descriptor = tool.descriptor.clone();
                for (field, _) in access.restricted_fields(tool.method) {
                    let schema = std::sync::Arc::make_mut(&mut descriptor.input_schema);
                    let fields = if tool.method == "meta/identity/create" {
                        &mut schema["properties"]["agents"]["items"]["properties"]
                    } else {
                        &mut schema["properties"]
                    };
                    if let Some(fields) = fields.as_object_mut() {
                        fields.remove(field);
                    }
                }
                if tool.method == super::SEND_METHOD && !uploads {
                    let schema = std::sync::Arc::make_mut(&mut descriptor.input_schema);
                    schema["properties"]["content"] =
                        json!({"type":"string","description":"The message."});
                }
                descriptor
            })
            .collect(),
    );
    result.next_cursor = tools
        .get(start + TOOL_PAGE)
        .map(|tool| tool.descriptor.name.to_string());
    Ok(result)
}

pub(super) fn list_field(method: &str) -> Option<&'static str> {
    if let Some(tool) = crate::approval_operations::tool(method) {
        return match tool.page {
            crate::approval_operations::Page::Rows(field)
            | crate::approval_operations::Page::ProjectedRows(field) => Some(field),
            crate::approval_operations::Page::NativeCursor
            | crate::approval_operations::Page::Single => None,
        };
    }
    match method {
        ROSTER => Some("identities"),
        "meta/console/inspect_identity" => Some("peers"),
        "meta/member_inbox" => Some("queued"),
        "meta/storage/doctor" => Some("diagnosis"),
        TOPOLOGY => Some("nodes"),
        "meta/agent_memory/manifest" => Some("records"),
        "meta/mobs/list" => Some("mobs"),
        "meta/schedule/list" => Some("schedules"),
        "meta/workgraph/orders/pairs" => Some("pairs"),
        "meta/list_members" | "meta/find_members" | "meta/mob_status" => Some("members"),
        "meta/routing/routes/list" => Some("routes"),
        "meta/workgraph/attention/list" => Some("attention"),
        "meta/console/attention" => Some("items"),
        _ => None,
    }
}

fn bounded(method: &str) -> bool {
    crate::approval_operations::tool(method)
        .is_some_and(|tool| tool.page == crate::approval_operations::Page::NativeCursor)
        || matches!(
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

pub(super) struct Page {
    field: &'static str,
    scoped: bool,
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
        let limit = row_window::limit(arguments.remove("limit").as_ref())
            .map_err(|message| ErrorData::invalid_params(message, None))?;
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
                .and_then(row_window::offset)
                .ok_or_else(|| ErrorData::invalid_params(row_window::INVALID_CURSOR, None))?,
        };
        // Preserve the MCP default limit on the Console read. An explicitly
        // paged result already has its total and cursor. Never slice twice.
        if crate::approval_operations::tool(method).is_some_and(|tool| {
            matches!(
                tool.page,
                crate::approval_operations::Page::ProjectedRows(_)
            )
        }) {
            arguments.insert("limit".into(), json!(limit));
            if offset > 0 {
                arguments.insert("cursor".into(), json!(row_window::cursor(offset)));
            }
            return Ok(None);
        }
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
            scoped,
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
        let unexpected = || ErrorData::internal_error("Unexpected Console list response", None);
        let mut total = 0;
        let end = self.offset.saturating_add(self.limit);
        // Page across consecutive collections without flattening the
        // domain's result or counting hidden and unavailable rows.
        let mut select = |rows: &mut Vec<Value>| {
            let count = rows.len();
            rows.truncate(end.saturating_sub(total));
            rows.drain(..self.offset.saturating_sub(total).min(count));
            total += count;
        };
        if self.field == "diagnosis" {
            let diagnosis = result.get_mut("diagnosis").ok_or_else(unexpected)?;
            for part in ["findings", "inventory"] {
                let rows = diagnosis
                    .get_mut(part)
                    .and_then(Value::as_array_mut)
                    .ok_or_else(unexpected)?;
                select(rows);
            }
        } else if self.field == "queued" {
            // An unread inbox part has no value. Preserve its state and
            // cause, even when every readable row is on a different page.
            for part in ["running", "waiting", "queued", "delivered", "ended"] {
                let part = result
                    .get_mut(part)
                    .and_then(Value::as_object_mut)
                    .ok_or_else(unexpected)?;
                if let Some(value) = part.get_mut("value") {
                    select(value.as_array_mut().ok_or_else(unexpected)?);
                }
            }
            if let Some(senders) = result.get_mut("senders") {
                select(senders.as_array_mut().ok_or_else(unexpected)?);
            }
        } else {
            let rows = result
                .get_mut(self.field)
                .and_then(Value::as_array_mut)
                .ok_or_else(unexpected)?;
            if matches!(self.field, "identities" | "members") {
                rows.retain(|row| self.matches(row));
                rows.sort_by(|a, b| row_name(a).cmp(&row_name(b)));
            }
            select(rows);
            match self.field {
                "identities" if self.scoped => {
                    for row in rows {
                        summarize_peers(row);
                    }
                }
                "peers" => summarize_peers(&mut result["identity"]),
                "schedules" => {
                    if let Some(others) = result
                        .get_mut("other_schedules")
                        .and_then(Value::as_array_mut)
                    {
                        select(others);
                    }
                }
                "nodes" => select(result["edges"].as_array_mut().ok_or_else(unexpected)?),
                _ => {}
            }
        }
        result["total"] = json!(total);
        result["next_cursor"] = json!((end < total).then(|| match revision {
            Some(r) => format!("revision:{r}:{}", row_window::cursor(end)),
            None => row_window::cursor(end),
        }));
        Ok(())
    }
}

/// An agent may have hundreds of links. The inspection returns those
/// separately under `peers`; avoid duplicating them in every roster row.
fn summarize_peers(row: &mut Value) {
    if let Some(object) = row.as_object_mut()
        && let Some(Value::Array(peers)) = object.remove("topology_peers")
    {
        object.insert("topology_peer_count".to_owned(), json!(peers.len()));
    }
}

fn row_name(row: &Value) -> Option<&str> {
    row["identity"]
        .as_str()
        .or_else(|| row["agent_identity"].as_str())
}
