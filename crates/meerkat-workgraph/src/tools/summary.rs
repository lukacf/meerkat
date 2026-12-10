//! Tool-only summary rows of the items a list read returned.
//!
//! `workgraph_list` and `workgraph_ready` can answer each item as one short
//! row, as `rows` in place of `items`: what a reader of a list needs to
//! choose an item (its id, title, status, priority, owner, revision, due
//! time, finish-by target, labels, evidence count and its two times) and
//! never the description or a reference. The page's own members (the total,
//! the cut, the cursor) are the read's, unchanged. The `answer` argument
//! names which a list answers, `summary` or `full`; a call that names none
//! gets the surface's own, rows on an agent's tool dispatch and the whole
//! items on the unscoped call a host serves. The whole items are answered
//! as a read answers them, with their targets. No domain request or stored
//! object gains the option.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::WorkItemId;
use crate::targets::{WorkGraphItemViewsResponse, WorkItemView};
use crate::types::{WorkPriority, WorkStatus};

use super::receipt::{OwnerHead, head};
use super::{MutationAnswer, WorkGraphToolError, WorkGraphToolErrorCode};

/// The most labels a row repeats. `labels_total` counts them all when more
/// exist.
const MAX_LABELS: usize = 8;

/// What a list tool answers with: the `answer` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ListAnswer {
    /// One short row for each item.
    Summary,
    /// The whole items, as the read returned them.
    Full,
}

impl ListAnswer {
    /// Read the `answer` argument of a list call. A call that names none is
    /// answered as the surface answers a write that names none: rows where
    /// a write answers its receipt, the whole items where it answers the
    /// whole item.
    pub(super) fn of(
        arguments: &Value,
        unnamed: MutationAnswer,
    ) -> Result<Self, WorkGraphToolError> {
        match arguments.get("answer") {
            None => Ok(match unnamed {
                MutationAnswer::Receipt => Self::Summary,
                MutationAnswer::Full => Self::Full,
            }),
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
                WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InvalidArguments,
                    "answer must be \"summary\" or \"full\"",
                )
            }),
        }
    }
}

/// One item of a list, in short.
#[derive(Serialize)]
struct Row<'a> {
    id: &'a WorkItemId,
    title: String,
    status: WorkStatus,
    priority: WorkPriority,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<OwnerHead>,
    revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    due_at: Option<DateTime<Utc>>,
    /// The item's finish-by target, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    finish_by: Option<DateTime<Utc>>,
    /// The item's first labels, each cut to a head.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    /// How many labels the item has, when `labels` does not hold them all.
    #[serde(skip_serializing_if = "Option::is_none")]
    labels_total: Option<usize>,
    /// The item's evidence references, withdrawn ones included.
    evidence_count: usize,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl<'a> Row<'a> {
    fn of(view: &'a WorkItemView) -> Self {
        let item = &view.item;
        Self {
            id: &item.id,
            title: head(&item.title),
            status: item.status,
            priority: item.priority,
            owner: item.owner.as_ref().map(OwnerHead::of),
            revision: item.revision,
            due_at: item.due_at,
            finish_by: view.targets.finish_by,
            labels: item
                .labels
                .iter()
                .take(MAX_LABELS)
                .map(|label| head(label))
                .collect(),
            labels_total: (item.labels.len() > MAX_LABELS).then_some(item.labels.len()),
            evidence_count: item.evidence_refs.len(),
            created_at: item.created_at,
            updated_at: item.updated_at,
        }
    }
}

fn not_encodable(what: &str, error: impl std::fmt::Display) -> WorkGraphToolError {
    WorkGraphToolError::new(
        WorkGraphToolErrorCode::InternalError,
        format!("WorkGraph {what} is not encodable: {error}"),
    )
}

/// The answer of a list read whose page is `page`: the page as the read
/// returned it, each item with its targets, or the same page with `rows`
/// in place of `items`.
pub(super) fn answer(
    answer: ListAnswer,
    page: &WorkGraphItemViewsResponse,
) -> Result<Value, WorkGraphToolError> {
    let mut value = serde_json::to_value(page).map_err(|error| not_encodable("page", error))?;
    if answer == ListAnswer::Full {
        return Ok(value);
    }
    let Value::Object(fields) = &mut value else {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            "WorkGraph page did not encode as an object",
        ));
    };
    let rows = page.items.iter().map(Row::of).collect::<Vec<_>>();
    let rows = serde_json::to_value(rows).map_err(|error| not_encodable("rows", error))?;
    fields.remove("items");
    fields.insert("rows".to_string(), rows);
    Ok(value)
}
