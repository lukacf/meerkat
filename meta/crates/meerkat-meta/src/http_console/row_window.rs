//! The Console and its MCP endpoint share the same bounds and offset
//! cursors. An offset counts visible rows in the order the caller reads.
use serde::Serialize;
use serde_json::{Value, json};

pub(super) const DEFAULT_ROWS: usize = 25;
pub(super) const MAX_ROWS: usize = 100;
pub(super) const INVALID_CURSOR: &str = "Invalid cursor. Use the previous next_cursor.";

pub(super) fn limit(value: Option<&Value>) -> Result<usize, &'static str> {
    match value {
        None => Ok(DEFAULT_ROWS),
        Some(raw) => raw
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_ROWS).contains(n))
            .ok_or("limit must be an integer from 1 to 100"),
    }
}

pub(super) fn offset(cursor: &str) -> Option<usize> {
    cursor.strip_prefix("offset:")?.parse().ok()
}

pub(super) fn cursor(position: usize) -> String {
    format!("offset:{position}")
}

/// The caller has already applied the audience and mob filters. Serialize
/// just the rows on this page. Older clients still get their full list
/// with no paging fields unless they request a window.
pub(super) fn project<T: Serialize>(
    params: &Value,
    field: &str,
    visible: &[T],
) -> Result<Value, &'static str> {
    if params.get("limit").is_none() && params.get("cursor").is_none() {
        return Ok(json!({(field): visible}));
    }
    let count = limit(params.get("limit"))?;
    let start = match params.get("cursor") {
        None => 0,
        Some(value) => value.as_str().and_then(offset).ok_or(INVALID_CURSOR)?,
    };
    let total = visible.len();
    let end = start.saturating_add(count).min(total);
    Ok(json!({
        (field): &visible[start.min(total)..end],
        "total": total,
        "next_cursor": (end < total).then(|| cursor(end)),
    }))
}
