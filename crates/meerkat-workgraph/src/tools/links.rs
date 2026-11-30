//! Tool-only links of the one WorkItem the ordinary get returned.
//!
//! `workgraph_get` with `include_links` answers, beside the item, every edge
//! that starts or ends at it, and for the item at each edge's other end the
//! short facts that say what the item is part of and what it waits for: its
//! id, title, status, owner, due time, evidence count and readiness. A
//! parent's children are its incoming `parent` links, so the same read
//! answers a checklist. No domain request or stored object gains the option.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::types::{WorkEdgeKind, WorkGraphSnapshotFilter, WorkStatus};
use crate::{WorkGraphService, WorkItemId, WorkNamespace};

use super::receipt::{OwnerHead, head};
use super::{WorkGraphToolError, WorkGraphToolErrorCode, map_error};

/// The most links one read answers. `links_total` counts them all.
pub(super) const MAX_LINKS: usize = 100;

/// Where the read's item stands on an edge.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum LinkDirection {
    /// The item is the edge's `from_id`.
    Outgoing,
    /// The item is the edge's `to_id`.
    Incoming,
}

/// One edge of the read's item, with the item at its other end in short.
#[derive(Serialize)]
struct Link<'a> {
    kind: WorkEdgeKind,
    direction: LinkDirection,
    id: &'a WorkItemId,
    title: String,
    status: WorkStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<OwnerHead>,
    #[serde(skip_serializing_if = "Option::is_none")]
    due_at: Option<DateTime<Utc>>,
    /// The other item's evidence references, withdrawn ones included.
    evidence_count: usize,
    /// Whether the other item is ready now, as `workgraph_ready` judges it.
    ready: bool,
}

fn invalid(message: &str) -> WorkGraphToolError {
    WorkGraphToolError::new(WorkGraphToolErrorCode::InvalidArguments, message)
}

/// Whether the call asks for the item's links: its `include_links` argument.
pub(super) fn asked(arguments: &Value) -> Result<bool, WorkGraphToolError> {
    match arguments.get("include_links") {
        None => Ok(false),
        Some(Value::Bool(asked)) => Ok(*asked),
        Some(_) => Err(invalid("include_links must be true or false")),
    }
}

/// Add the links of the item `item_id` to `answer`, the read's answer of
/// that item.
///
/// Called only after the existing get has checked scope and read the item.
/// The links come from one observation of the item's namespace through the
/// service's own snapshot read, so a reader sees of a linked item what that
/// read gives it: an edge whose other item the read does not answer is left
/// out whole, and is not counted.
pub(super) async fn add_to(
    service: &WorkGraphService,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    answer: &mut Value,
) -> Result<(), WorkGraphToolError> {
    let snapshot = service
        .snapshot_uncut(WorkGraphSnapshotFilter {
            realm_id: Some(realm_id.to_string()),
            namespace: Some(namespace.clone()),
            all_namespaces: false,
            statuses: Vec::new(),
            labels: Vec::new(),
            include_terminal: true,
            limit: None,
            cursor: None,
        })
        .await
        .map_err(map_error)?;
    let ready = snapshot.ready_item_ids.iter().collect::<BTreeSet<_>>();
    let items = snapshot
        .items
        .iter()
        .map(|other| (&other.id, other))
        .collect::<BTreeMap<_, _>>();
    let mut links = Vec::new();
    for edge in &snapshot.edges {
        let (direction, other_id) = if edge.from_id == *item_id {
            (LinkDirection::Outgoing, &edge.to_id)
        } else if edge.to_id == *item_id {
            (LinkDirection::Incoming, &edge.from_id)
        } else {
            continue;
        };
        let Some(other) = items.get(other_id) else {
            continue;
        };
        links.push(Link {
            kind: edge.kind,
            direction,
            id: &other.id,
            title: head(&other.title),
            status: other.status,
            owner: other.owner.as_ref().map(OwnerHead::of),
            due_at: other.due_at,
            evidence_count: other.evidence_refs.len(),
            ready: ready.contains(&other.id),
        });
    }
    let total = links.len();
    links.truncate(MAX_LINKS);
    let Value::Object(fields) = answer else {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            "WorkGraph item answer did not encode as an object",
        ));
    };
    let encoded = serde_json::to_value(&links).map_err(|error| {
        WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            format!("WorkGraph links are not encodable: {error}"),
        )
    })?;
    fields.insert("links".to_string(), encoded);
    fields.insert("links_total".to_string(), Value::from(total));
    if total > MAX_LINKS {
        fields.insert("links_truncated".to_string(), Value::Bool(true));
    }
    Ok(())
}
