//! Tool-only links of the one WorkItem the ordinary get returned.
//!
//! `workgraph_get` with `include_links` answers, beside the item, every edge
//! that starts or ends at it, and for the item at each edge's other end the
//! short facts that say what the item is part of and what it waits for: its
//! id, title, status, owner, due time, evidence count and readiness. A
//! parent's children are its incoming `parent` links, so the same read
//! answers a checklist. No domain request or stored object gains the option.
//!
//! The read asks the store for the item's edges by its id and for the
//! linked items by theirs. It reads no list of a namespace's items and no
//! history. How the edges are found is the store's: the bundled SQLite store
//! passes over the namespace's edge rows by their two id columns and decodes
//! only the rows that match.
//!
//! A caller confined to one item ([`LinkScope::Named`]) is answered nothing
//! of another item: only the links to the items it was named, each as its
//! kind, its direction and that id.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::types::{WorkEdge, WorkEdgeKind, WorkStatus};
use crate::{WorkGraphService, WorkItemId, WorkNamespace};

use super::receipt::{OwnerHead, head};
use super::{WorkGraphToolError, WorkGraphToolErrorCode, map_error};

/// The most links one read answers. `links_total` counts them all.
pub(super) const MAX_LINKS: usize = 100;

/// What a surface lets a read answer of an item's links. The surface hands
/// it in; nothing a call names changes it.
pub(crate) enum LinkScope {
    /// Every link, with the item at its other end in short. The caller may
    /// read the items of the namespace.
    Whole,
    /// The caller may read one item only. Of its links, only those to
    /// these items are answered (the items its own projection names), each
    /// as the link's kind, its direction and the id: nothing of the item
    /// at the other end is read or answered. A link to any other item is
    /// not answered and not counted, so the answer does not tell whether
    /// such an item exists or what state it is in.
    Named(BTreeSet<WorkItemId>),
}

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

/// One edge of the read's item to an item the caller was named: the link
/// and the id, and nothing of the item.
#[derive(Serialize)]
struct NamedLink<'a> {
    kind: WorkEdgeKind,
    direction: LinkDirection,
    id: &'a WorkItemId,
}

fn invalid(message: &str) -> WorkGraphToolError {
    WorkGraphToolError::new(WorkGraphToolErrorCode::InvalidArguments, message)
}

fn not_encodable(error: serde_json::Error) -> WorkGraphToolError {
    WorkGraphToolError::new(
        WorkGraphToolErrorCode::InternalError,
        format!("WorkGraph links are not encodable: {error}"),
    )
}

/// Whether the call asks for the item's links: its `include_links` argument.
pub(super) fn asked(arguments: &Value) -> Result<bool, WorkGraphToolError> {
    match arguments.get("include_links") {
        None => Ok(false),
        Some(Value::Bool(asked)) => Ok(*asked),
        Some(_) => Err(invalid("include_links must be true or false")),
    }
}

/// The direction of `edge` as seen from `item_id`, and the id at its other
/// end.
fn seen_from<'a>(edge: &'a WorkEdge, item_id: &WorkItemId) -> (LinkDirection, &'a WorkItemId) {
    if edge.from_id == *item_id {
        (LinkDirection::Outgoing, &edge.to_id)
    } else {
        (LinkDirection::Incoming, &edge.from_id)
    }
}

/// Add the links of the item `item_id` to `answer`, the read's answer of
/// that item.
///
/// Called only after the existing get has checked scope and read the item.
/// The item's edges are read by its id; a reader a named audience could
/// hide something from is given, and counted, only the edges whose other
/// item it is given ([`WorkGraphService::item_edges`]). Under
/// [`LinkScope::Whole`] the item at each edge's other end is read by its id
/// through the service's own get, so a reader sees of a linked item what
/// that read gives it: an edge whose other item the read does not answer is
/// left out. `links_total` counts the edges the reader was given. Under
/// [`LinkScope::Named`] no other item is read at all.
pub(super) async fn add_to(
    service: &WorkGraphService,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    scope: &LinkScope,
    answer: &mut Value,
) -> Result<(), WorkGraphToolError> {
    let mut edges = service
        .item_edges(realm_id, namespace, item_id)
        .await
        .map_err(map_error)?;
    let (total, encoded) = match scope {
        LinkScope::Whole => {
            let total = edges.len();
            edges.truncate(MAX_LINKS);
            let linked = service
                .linked_items(realm_id, namespace, item_id, edges)
                .await
                .map_err(map_error)?;
            let links = linked
                .iter()
                .map(|link| {
                    let (direction, _) = seen_from(&link.edge, item_id);
                    Link {
                        kind: link.edge.kind,
                        direction,
                        id: &link.other.id,
                        title: head(&link.other.title),
                        status: link.other.status,
                        owner: link.other.owner.as_ref().map(OwnerHead::of),
                        due_at: link.other.due_at,
                        evidence_count: link.other.evidence_refs.len(),
                        ready: link.ready,
                    }
                })
                .collect::<Vec<_>>();
            (total, serde_json::to_value(&links).map_err(not_encodable)?)
        }
        LinkScope::Named(named) => {
            let mut links = edges
                .iter()
                .filter_map(|edge| {
                    let (direction, id) = seen_from(edge, item_id);
                    named.contains(id).then_some(NamedLink {
                        kind: edge.kind,
                        direction,
                        id,
                    })
                })
                .collect::<Vec<_>>();
            let total = links.len();
            links.truncate(MAX_LINKS);
            (total, serde_json::to_value(&links).map_err(not_encodable)?)
        }
    };
    let Value::Object(fields) = answer else {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            "WorkGraph item answer did not encode as an object",
        ));
    };
    fields.insert("links".to_string(), encoded);
    fields.insert("links_total".to_string(), Value::from(total));
    if total > MAX_LINKS {
        fields.insert("links_truncated".to_string(), Value::Bool(true));
    }
    Ok(())
}
