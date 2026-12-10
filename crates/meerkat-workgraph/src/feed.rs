//! The event feed: an event as its store recorded it (the event, who wrote
//! it, and the labels its item carried before it), the page of such records
//! a feed read answers, and the feed filters a reader asks beside the scope
//! and paging of the event filter.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::types::{WorkGraphEvent, WorkOwnerKey};

/// One event of the ledger as its store recorded it: the event itself, the
/// host's key of the caller whose call wrote it, and the labels its item
/// carried before it when the event changed them.
///
/// [`WorkGraphEvent`] is the event; the two facts beside it are recorded by a
/// store that has an attributed face
/// ([`WorkGraphStore::attributed`](crate::WorkGraphStore::attributed)), in
/// the mutation that appends the event. As JSON a record is the event's own
/// object with `actor` and `previous_labels` beside the event's members,
/// each left out when it is not recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkGraphEventRecord {
    /// The event.
    #[serde(flatten)]
    pub event: WorkGraphEvent,
    /// The host's key of whoever wrote this event. For a write that
    /// carries no mark it is the caller the host bound to the writing
    /// service: a mob member's key for a member's session, a session key
    /// for a session that is no member's. For an item write that carries a
    /// mark for the attention weighing ledger it is the writer the host
    /// named in the mark: a member's key, or the host operator's principal
    /// as a key of the kind principal. It is never taken from a request.
    /// Absent on an event written with no caller bound and no writer
    /// named, on a marked write whose principal is no valid owner key, on
    /// every event an earlier release wrote and on every event of a store
    /// with no attributed face: such an event is nobody's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<WorkOwnerKey>,
    /// The labels the item carried before this event, on an event that
    /// changed them; the labels after it are those of the item in the
    /// event's payload. Absent on an event that changed no label and on
    /// every event an earlier release wrote. A label feed keeps an event
    /// whose item carried the asked labels before it or after it, so the
    /// event that takes a label off an item is still in that label's feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_labels: Option<BTreeSet<String>>,
}

impl WorkGraphEventRecord {
    /// `event` with nothing recorded beside it: nobody's own, no label
    /// change.
    pub fn new(event: WorkGraphEvent) -> Self {
        Self {
            event,
            actor: None,
            previous_labels: None,
        }
    }

    /// This record as written for `actor`. `None` leaves the event nobody's
    /// own.
    #[must_use]
    pub fn written_by(mut self, actor: Option<&WorkOwnerKey>) -> Self {
        self.actor = actor.cloned();
        self
    }

    /// This record with the labels its item carried before the event, for an
    /// event that changed them (`None` for one that did not).
    #[must_use]
    pub fn with_previous_labels(mut self, previous_labels: Option<BTreeSet<String>>) -> Self {
        self.previous_labels = previous_labels;
        self
    }
}

impl From<WorkGraphEvent> for WorkGraphEventRecord {
    fn from(event: WorkGraphEvent) -> Self {
        Self::new(event)
    }
}

/// One page of the event feed
/// ([`WorkGraphService::events_page_in_feed`](crate::WorkGraphService::events_page_in_feed)):
/// the members of the event page answer
/// ([`WorkGraphEventsResponse`](crate::WorkGraphEventsResponse)), with each
/// event as its store recorded it. As JSON it is that answer with `actor`
/// and `previous_labels` beside the members of each event, so a reader of
/// the event page answer reads it as that answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkGraphFeedPage {
    pub events: Vec<WorkGraphEventRecord>,
    /// More of the feed may follow this page: matching events exist after
    /// the last event returned, or, for a feed that asks a label or leaves
    /// out the caller's own events, the read ended at the bound of one call
    /// before the ledger did. Absent only from a server that predates the
    /// field, which does not mean the page is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Pass back as `after_seq` for the next page: the `seq` of the last
    /// event returned, or, where a filtered feed ended at the bound of one
    /// call, of the last event that call examined, which no event returned
    /// follows. Present exactly when `truncated` is true, except on a full
    /// `limit: 0` page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after_seq: Option<i64>,
    /// The ledger's highest sequence in the namespace at this read, internal
    /// execution events included. Absent when the ledger is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_high_water_mark: Option<i64>,
}

impl WorkGraphFeedPage {
    pub(crate) fn new(
        events: Vec<WorkGraphEventRecord>,
        truncated: Option<bool>,
        next_after_seq: Option<i64>,
        event_high_water_mark: Option<i64>,
    ) -> Self {
        Self {
            events,
            truncated,
            next_after_seq,
            event_high_water_mark,
        }
    }
}

/// What a reader of the event feed asks beside the scope and paging of
/// [`WorkGraphEventFilter`](crate::WorkGraphEventFilter). The service keeps
/// both filters itself: it reads on until a page is full or one call has
/// examined its bound of the ledger, so a page that says more follow is
/// full or ended at that bound, and its `next_after_seq` reads on either
/// way. Both read what a store records beside an event,
/// so on a store with no attributed face either one is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkGraphFeedFilter {
    /// Keep only the events of items that carried every one of these labels
    /// before the event or after it: the labels recorded from before a
    /// change (`previous_labels`), and those of the item's snapshot in the
    /// event. The event that takes a label off an item is therefore still in
    /// that label's feed; the item's later events are not. An event with no
    /// item matches no label. Empty keeps every event.
    pub labels: BTreeSet<String>,
    /// Leave out the events the caller itself wrote. The caller is the one
    /// the host bound to the service that reads, never a value of the
    /// request; an event with no actor is nobody's own and is kept. A
    /// service with no bound caller refuses the request.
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

    /// Whether this filter asks anything: a label, or the feed without the
    /// caller's own events.
    pub(crate) fn asks_anything(&self) -> bool {
        self.exclude_own || !self.labels.is_empty()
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

/// Whether a feed read keeps `record`:
///
/// - `excluded`: an event whose actor is that key is left out; an event
///   with no actor is nobody's own and is kept.
/// - `labels`: an event is kept when its item carried every asked label
///   after the event (the item snapshot in the payload) or every asked label
///   before it (`previous_labels`, recorded with an event that changed the
///   labels). An event that holds no item snapshot is in no label's feed.
pub(crate) fn event_passes_feed(
    record: &WorkGraphEventRecord,
    labels: &BTreeSet<String>,
    excluded: Option<&WorkOwnerKey>,
) -> bool {
    if excluded.is_some() && record.actor.as_ref() == excluded {
        return false;
    }
    if labels.is_empty() {
        return true;
    }
    let after = event_item_labels(&record.event)
        .is_some_and(|carried| labels.iter().all(|label| carried.contains(label.as_str())));
    after
        || record
            .previous_labels
            .as_ref()
            .is_some_and(|carried| labels.iter().all(|label| carried.contains(label)))
}
