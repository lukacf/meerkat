//! The feed filters of the public event read: what a reader asks to have
//! kept or left out beside the scope and paging of the event filter.

use std::collections::BTreeSet;

use crate::types::{WorkGraphEvent, WorkOwnerKey};

/// What a reader of the event feed asks beside the scope and paging of
/// [`WorkGraphEventFilter`](crate::WorkGraphEventFilter). The service keeps
/// both filters itself, on every store: it reads on until a page is full,
/// so a page that says more follow is full whatever the store's own read
/// does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkGraphFeedFilter {
    /// Keep only the events of items that carried every one of these labels
    /// before the event or after it: the labels an event records from before
    /// a change (`previous_labels`), and those of the item's snapshot in the
    /// event. The event that takes a label off an item is therefore still in
    /// that label's feed; the item's later events are not. An event with no
    /// item matches no label. Empty keeps every event.
    pub labels: BTreeSet<String>,
    /// Leave out the events the caller itself wrote. The caller is the one
    /// the host bound to the service that reads, never a value of the
    /// request; an event with no actor is nobody's own and is kept. A
    /// service with no bound caller refuses the request, and so does one
    /// whose store does not name the actor on the events it builds.
    pub exclude_own: bool,
}

impl WorkGraphFeedFilter {
    /// A feed filter that keeps only the events under every one of `labels`.
    #[must_use]
    pub fn with_labels(mut self, labels: BTreeSet<String>) -> Self {
        self.labels = labels;
        self
    }

    /// A feed filter that leaves out the caller's own events when
    /// `exclude_own` is true.
    #[must_use]
    pub fn excluding_own(mut self, exclude_own: bool) -> Self {
        self.exclude_own = exclude_own;
        self
    }
}

/// The labels the event's item carries after the event: those of the item
/// snapshot an item event holds. `None` for an event that holds no item
/// snapshot.
fn event_item_labels(event: &WorkGraphEvent) -> Option<BTreeSet<&str>> {
    let item = event.payload.get("item")?;
    Some(
        item.get("labels")
            .and_then(serde_json::Value::as_array)
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Whether a feed read keeps `event`:
///
/// - `excluded`: an event whose actor is that key is left out; an event
///   with no actor is nobody's own and is kept.
/// - `labels`: an event is kept when its item carried every asked label
///   after the event (the item snapshot in the payload) or every asked label
///   before it (`previous_labels`, present on an event that changed the
///   labels). An event that holds no item snapshot is in no label's feed.
pub(crate) fn event_passes_feed(
    event: &WorkGraphEvent,
    labels: &BTreeSet<String>,
    excluded: Option<&WorkOwnerKey>,
) -> bool {
    if excluded.is_some() && event.actor.as_ref() == excluded {
        return false;
    }
    if labels.is_empty() {
        return true;
    }
    let after = event_item_labels(event)
        .is_some_and(|carried| labels.iter().all(|label| carried.contains(label.as_str())));
    after
        || event
            .previous_labels
            .as_ref()
            .is_some_and(|carried| labels.iter().all(|label| carried.contains(label)))
}
