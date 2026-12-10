//! Tool-only evidence pages over the one WorkItem the ordinary get returned.
//! The cursor binds its append position to that item's scope and revision;
//! it is neither read authority nor a persisted historical snapshot.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::read_page::{self, PageRead};
use crate::{WorkEvidenceRef, WorkItemId, WorkNamespace};

use super::{WorkGraphToolError, WorkGraphToolErrorCode, map_error};

pub(super) const MAX_EVIDENCE_LIMIT: usize = 20;

/// The order a read pages an item's evidence in: the `evidence_order`
/// argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EvidenceOrder {
    /// From the newest reference toward the oldest: the order a read that
    /// names none pages in.
    #[default]
    NewestFirst,
    /// From the first reference the item was given toward the newest.
    OldestFirst,
}

impl EvidenceOrder {
    /// The `order` a page of this order names itself by.
    const fn page_order(self) -> &'static str {
        match self {
            Self::NewestFirst => "append_position_desc",
            Self::OldestFirst => "append_position_asc",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceCursor {
    realm_id: String,
    namespace: WorkNamespace,
    item_id: WorkItemId,
    revision: u64,
    /// A newest-first walk: the next page contains only original positions
    /// below this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<usize>,
    /// An oldest-first walk: the next page begins at this original
    /// position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<usize>,
}

#[derive(Serialize)]
struct EvidenceEntry<'a> {
    position: usize,
    withdrawn: bool,
    evidence: &'a WorkEvidenceRef,
}

#[derive(Serialize)]
struct EvidencePage<'a> {
    order: &'static str,
    /// Full evidence vector length, including earlier pages and withdrawals.
    total: usize,
    returned: usize,
    limit: usize,
    /// Positions remain after this page in its order (older ones for a
    /// newest-first page, newer ones for an oldest-first page), not whether
    /// this is full history.
    truncated: bool,
    next_cursor: Option<String>,
    entries: Vec<EvidenceEntry<'a>>,
}

fn invalid(message: &str) -> WorkGraphToolError {
    WorkGraphToolError::new(WorkGraphToolErrorCode::InvalidArguments, message)
}

/// Called only after the existing get has checked scope and read the item.
/// No domain request or stored object gains presentation options. The item
/// is answered with its targets beside its released members.
pub(super) fn project(
    view: crate::WorkItemView,
    arguments: &Value,
) -> Result<Value, WorkGraphToolError> {
    let Some(limit) = arguments.get("evidence_limit") else {
        if arguments.get("evidence_cursor").is_some() {
            return Err(invalid("an evidence cursor requires evidence_limit"));
        }
        if arguments.get("evidence_order").is_some() {
            return Err(invalid(
                "evidence_order orders an evidence page and requires evidence_limit",
            ));
        }
        return Ok(json!({ "item": view }));
    };
    let item = &view.item;
    if arguments.get("cursor").is_some() {
        return Err(invalid(
            "use evidence_cursor with evidence_limit; cursor does not continue evidence pages",
        ));
    }
    let limit = limit
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| (1..=MAX_EVIDENCE_LIMIT).contains(value))
        .ok_or_else(|| invalid("evidence_limit must be an integer from 1 through 20"))?;
    let order = match arguments.get("evidence_order") {
        None => EvidenceOrder::default(),
        Some(value) => serde_json::from_value::<EvidenceOrder>(value.clone())
            .map_err(|_| invalid("evidence_order must be \"newest_first\" or \"oldest_first\""))?,
    };

    let total = item.evidence_refs.len();
    // Where this page begins in its order: for a newest-first page the
    // position just above its first entry, for an oldest-first page the
    // position of its first entry.
    let at = match arguments.get("evidence_cursor") {
        None => match order {
            EvidenceOrder::NewestFirst => total,
            EvidenceOrder::OldestFirst => 0,
        },
        Some(raw) => {
            let raw = raw
                .as_str()
                .ok_or_else(|| invalid("an evidence cursor must be a string"))?;
            let cursor = read_page::decode_cursor::<EvidenceCursor>(raw, PageRead::Evidence)
                .map_err(map_error)?;
            let key = cursor.key;
            if cursor.anchor.is_some()
                || key.realm_id != item.realm_id
                || key.namespace != item.namespace
                || key.item_id != item.id
            {
                return Err(invalid(
                    "evidence cursor does not belong to this item and scope",
                ));
            }
            if key.revision != item.revision {
                return Err(WorkGraphToolError::new(
                    WorkGraphToolErrorCode::Conflict,
                    "evidence cursor revision is stale; restart the read without a cursor",
                ));
            }
            // A cursor continues the walk it was made in: it holds the
            // position of exactly one order.
            let position = match (order, key.before, key.from) {
                (EvidenceOrder::NewestFirst, Some(before), None) => before,
                (EvidenceOrder::OldestFirst, None, Some(from)) => from,
                (EvidenceOrder::NewestFirst, None, Some(_)) => {
                    return Err(invalid(
                        "evidence cursor continues an oldest-first read; pass evidence_order \"oldest_first\" with it or restart without the cursor",
                    ));
                }
                (EvidenceOrder::OldestFirst, Some(_), None) => {
                    return Err(invalid(
                        "evidence cursor continues a newest-first read; omit evidence_order with it or restart without the cursor",
                    ));
                }
                (_, None, None) | (_, Some(_), Some(_)) => {
                    return Err(invalid("evidence cursor holds no single position"));
                }
            };
            if position > total {
                return Err(invalid(
                    "evidence cursor position is outside this item's history",
                ));
            }
            position
        }
    };

    // The page's positions, lowest first, and where the walk continues when
    // positions remain in its order.
    let (positions, next) = match order {
        EvidenceOrder::NewestFirst => {
            let start = at.saturating_sub(limit);
            (start..at, (start > 0).then_some((Some(start), None)))
        }
        EvidenceOrder::OldestFirst => {
            let end = at.saturating_add(limit).min(total);
            (at..end, (end < total).then_some((None, Some(end))))
        }
    };
    let entry = |position: usize| EvidenceEntry {
        position,
        // Read against the full vector, including withdrawals that another
        // page already returned and later reuse of the same id.
        withdrawn: item.is_evidence_withdrawn(position),
        evidence: &item.evidence_refs[position],
    };
    let entries = match order {
        EvidenceOrder::NewestFirst => positions.rev().map(entry).collect::<Vec<_>>(),
        EvidenceOrder::OldestFirst => positions.map(entry).collect::<Vec<_>>(),
    };
    let next_cursor = match next {
        Some((before, from)) => Some(
            read_page::encode_cursor(
                PageRead::Evidence,
                &EvidenceCursor {
                    realm_id: item.realm_id.clone(),
                    namespace: item.namespace.clone(),
                    item_id: item.id.clone(),
                    revision: item.revision,
                    before,
                    from,
                },
                None,
            )
            .map_err(map_error)?,
        ),
        None => None,
    };
    let page = EvidencePage {
        order: order.page_order(),
        total,
        returned: entries.len(),
        limit,
        truncated: next_cursor.is_some(),
        next_cursor,
        entries,
    };
    let mut item_value = serde_json::to_value(&view).map_err(|error| {
        WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            format!("WorkGraph item is not encodable: {error}"),
        )
    })?;
    let Value::Object(fields) = &mut item_value else {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            "WorkGraph item did not encode as an object",
        ));
    };
    // Keep an incomplete page distinct from the authoritative stored vector.
    fields.remove("evidence_refs");
    Ok(json!({ "item": item_value, "evidence_page": page }))
}
