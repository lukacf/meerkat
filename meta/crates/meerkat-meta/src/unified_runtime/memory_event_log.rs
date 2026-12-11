//! The event log a gateway keeps in the memory of its process: the newest
//! rows within a declared retention, a query that copies only what it
//! answers, and a typed refusal for a reader whose cursor the log can no
//! longer serve.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::num::{NonZeroU64, NonZeroUsize};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use super::event_log::{
    EventLogError, EventLogStore, EventQuery, EventQueryOptions, PersistedEvent,
};
use crate::types::UnifiedEvent;

/// How much a [`MemoryEventLogStore`] keeps: its newest rows within both
/// limits. A limit that is `None` does not apply.
///
/// [`EventLogRetention::default`] is what a declaration that names no limit
/// gets: [`Self::DEFAULT_MAX_EVENTS`] rows and [`Self::DEFAULT_MAX_BYTES`]
/// bytes. [`EventLogRetention::unbounded`] keeps every row for as long as
/// the store lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventLogRetention {
    max_events: Option<NonZeroUsize>,
    max_bytes: Option<NonZeroU64>,
}

impl EventLogRetention {
    /// The rows kept when a declaration names no `max_events`.
    pub const DEFAULT_MAX_EVENTS: usize = 50_000;
    /// The bytes kept when a declaration names no `max_bytes`.
    pub const DEFAULT_MAX_BYTES: u64 = 64 * 1024 * 1024;

    /// No limit: every row is kept for as long as the store lives.
    #[must_use]
    pub const fn unbounded() -> Self {
        Self {
            max_events: None,
            max_bytes: None,
        }
    }

    /// At most `max_events` rows; the byte limit stays as it is.
    #[must_use]
    pub const fn with_max_events(mut self, max_events: NonZeroUsize) -> Self {
        self.max_events = Some(max_events);
        self
    }

    /// At most `max_bytes` bytes of rows, as the store counts them (see
    /// [`MemoryEventLogStore`]); the row limit stays as it is.
    #[must_use]
    pub const fn with_max_bytes(mut self, max_bytes: NonZeroU64) -> Self {
        self.max_bytes = Some(max_bytes);
        self
    }

    /// The row limit, when there is one.
    #[must_use]
    pub const fn max_events(&self) -> Option<NonZeroUsize> {
        self.max_events
    }

    /// The byte limit, when there is one.
    #[must_use]
    pub const fn max_bytes(&self) -> Option<NonZeroU64> {
        self.max_bytes
    }

    /// Whether neither limit applies.
    #[must_use]
    pub const fn is_unbounded(&self) -> bool {
        self.max_events.is_none() && self.max_bytes.is_none()
    }

    fn exceeded_by(&self, rows: usize, bytes: u64) -> bool {
        self.max_events.is_some_and(|max| rows > max.get())
            || self.max_bytes.is_some_and(|max| bytes > max.get())
    }
}

impl Default for EventLogRetention {
    /// [`Self::DEFAULT_MAX_EVENTS`] rows and [`Self::DEFAULT_MAX_BYTES`]
    /// bytes.
    fn default() -> Self {
        Self {
            max_events: NonZeroUsize::new(Self::DEFAULT_MAX_EVENTS),
            max_bytes: NonZeroU64::new(Self::DEFAULT_MAX_BYTES),
        }
    }
}

/// Which way an event log refused a query's cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventLogCursorRefusalKind {
    /// Rows the query could have selected are not in the log any more: they
    /// were dropped after its cursor, or its cursor lies before the first
    /// row this log ever held (a cursor of another log, whose rows this one
    /// never had). The reader lost rows. Also the answer to a query that
    /// asked for a complete answer
    /// ([`EventQueryOptions::require_complete`]) with no cursor, when rows
    /// of its selection were dropped.
    HistoryTrimmed,
    /// The cursor is past the newest row the log holds: it is not a cursor
    /// of this log (a cursor kept from a process that has since stopped,
    /// for one).
    CursorAhead,
}

impl EventLogCursorRefusalKind {
    /// The `data.kind` of the refusal on the wire.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::HistoryTrimmed => "event_log_history_trimmed",
            Self::CursorAhead => "event_log_cursor_ahead",
        }
    }
}

/// An event log's refusal of a query's cursor: the reader is told that the
/// log cannot serve the rows after it, never answered as if nothing were
/// missing.
///
/// A store returns it boxed from [`EventLogStore::query`] or
/// [`EventLogStore::query_with_options`]; `meta/query_events` answers it as
/// the JSON-RPC error `-32063` with these fields, and
/// [`Self::resume_after_seq`], as its `data`. A store of a host's own that
/// drops rows returns the same type to be answered the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventLogCursorRefusal {
    kind: EventLogCursorRefusalKind,
    after_seq: u64,
    earliest_retained_seq: u64,
    latest_seq: u64,
}

impl EventLogCursorRefusal {
    /// Rows after `after_seq` that the query could have selected are not in
    /// the log. `earliest_retained_seq` and `latest_seq` are the oldest and
    /// the newest row the log holds; `after_seq` is 0 for a query that had
    /// no cursor.
    #[must_use]
    pub const fn history_trimmed(
        after_seq: u64,
        earliest_retained_seq: u64,
        latest_seq: u64,
    ) -> Self {
        Self {
            kind: EventLogCursorRefusalKind::HistoryTrimmed,
            after_seq,
            earliest_retained_seq,
            latest_seq,
        }
    }

    /// `after_seq` is past `latest_seq`, the newest row the log holds.
    /// Both sequence numbers are 0 for a log that holds no row.
    #[must_use]
    pub const fn cursor_ahead(after_seq: u64, earliest_retained_seq: u64, latest_seq: u64) -> Self {
        Self {
            kind: EventLogCursorRefusalKind::CursorAhead,
            after_seq,
            earliest_retained_seq,
            latest_seq,
        }
    }

    /// Which way the cursor was refused.
    #[must_use]
    pub const fn kind(&self) -> EventLogCursorRefusalKind {
        self.kind
    }

    /// The query's cursor; 0 for a query that had none.
    #[must_use]
    pub const fn after_seq(&self) -> u64 {
        self.after_seq
    }

    /// The oldest row the log holds; 0 when it holds none.
    #[must_use]
    pub const fn earliest_retained_seq(&self) -> u64 {
        self.earliest_retained_seq
    }

    /// The newest row the log holds; 0 when it holds none.
    #[must_use]
    pub const fn latest_seq(&self) -> u64 {
        self.latest_seq
    }

    /// The cursor a reader reads on with, once it has accepted that rows
    /// are missing: one below the oldest row the log holds, so the next
    /// query starts at that row. `None` for a log that holds no row: the
    /// reader sends no cursor. It is the same for both kinds, so a reader
    /// needs one branch for them, and a query with it is not refused unless
    /// further rows were dropped in the meantime.
    #[must_use]
    pub const fn resume_after_seq(&self) -> Option<u64> {
        match self.earliest_retained_seq {
            0 => None,
            earliest => Some(earliest - 1),
        }
    }
}

impl std::fmt::Display for EventLogCursorRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            EventLogCursorRefusalKind::HistoryTrimmed => write!(
                f,
                "event log rows after seq {} are not in the log: the oldest row kept is seq {} \
                 and the newest seq {}",
                self.after_seq, self.earliest_retained_seq, self.latest_seq,
            )?,
            EventLogCursorRefusalKind::CursorAhead => write!(
                f,
                "event log cursor seq {} is past the newest row of this log (seq {}): the cursor \
                 is not of this log",
                self.after_seq, self.latest_seq
            )?,
        }
        match self.resume_after_seq() {
            Some(resume_after_seq) => write!(f, "; read on with after_seq {resume_after_seq}"),
            None => write!(f, "; read on with no after_seq"),
        }
    }
}

impl std::error::Error for EventLogCursorRefusal {}

struct Row {
    event: Arc<PersistedEvent>,
    bytes: u64,
}

/// A held row in the index of held ids: equal and hashed by its id, so the
/// id is stored once.
struct HeldId(Arc<PersistedEvent>);

impl Borrow<str> for HeldId {
    fn borrow(&self) -> &str {
        &self.0.id
    }
}

impl Hash for HeldId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.as_str().hash(state);
    }
}

impl PartialEq for HeldId {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for HeldId {}

/// The mob a row or a query names, with its incarnation.
type Selection = (
    Option<String>,
    Option<meerkat_core::service::MobIncarnationId>,
);

/// The newest dropped row of one selection, of each of its members and of
/// each of its event types.
#[derive(Default)]
struct SelectionMarks {
    any: u64,
    members: HashMap<String, u64>,
    event_types: HashMap<String, u64>,
}

/// Marks kept; past twice as many, the oldest are forgotten down to this.
const DROP_MARKS_KEPT: usize = 4096;

#[derive(Default)]
struct State {
    /// Ascending by `seq`.
    rows: VecDeque<Row>,
    /// The ids of `rows`.
    ids: HashSet<HeldId>,
    bytes: u64,
    /// The lowest `seq` of a row this log ever held.
    first_seq: Option<u64>,
    /// The newest row dropped, whatever it was.
    dropped_through: Option<u64>,
    /// The latest time any dropped row carries.
    newest_dropped_ms: Option<u64>,
    dropped: HashMap<Selection, SelectionMarks>,
    marks: usize,
    /// No mark that was forgotten is above this.
    forgotten_through: Option<u64>,
}

impl State {
    /// Take one appended row: keep it, unless the log holds its id or it
    /// lies at or before the newest row dropped. A row that is not kept is
    /// handed back, to be freed once the lock is released.
    fn take(&mut self, event: PersistedEvent, bytes: u64) -> Option<PersistedEvent> {
        if self.ids.contains(event.id.as_str()) {
            // The ingestion engine sends a row again when it could not tell
            // that the store took it: the row is here.
            return Some(event);
        }
        if self.dropped_through.is_some_and(|mark| event.seq <= mark) {
            // Before the rows kept: a dropped row sent again, or a row that
            // arrives after rows above it were dropped. It is not kept, and
            // a reader of its selection is told so.
            self.note_dropped(&event);
            return Some(event);
        }
        let event = Arc::new(event);
        self.ids.insert(HeldId(Arc::clone(&event)));
        self.bytes = self.bytes.saturating_add(bytes);
        let seq = event.seq;
        self.first_seq = Some(self.first_seq.map_or(seq, |first| first.min(seq)));
        let row = Row { event, bytes };
        if self.rows.back().is_none_or(|newest| newest.event.seq < seq) {
            self.rows.push_back(row);
        } else {
            // A row below the newest one held. One engine hands a store its
            // rows in rising order, and the rows of a batch it sends again
            // are held and were ignored above, so a stock gateway does not
            // come here. A host does when a second engine feeds a store the
            // host kept (a new event log started over it): each such row is
            // put in its place, which moves up to half the rows held.
            let at = self.rows.partition_point(|kept| kept.event.seq <= seq);
            self.rows.insert(at, row);
        }
        None
    }

    /// Drop the oldest rows until the log is within `retention`. The newest
    /// row stays, whatever it weighs. The dropped rows are handed back to be
    /// freed once the lock is released.
    fn trim(&mut self, retention: &EventLogRetention, freed: &mut Vec<Row>) {
        while self.rows.len() > 1 && retention.exceeded_by(self.rows.len(), self.bytes) {
            let Some(row) = self.rows.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(row.bytes);
            self.ids.remove(row.event.id.as_str());
            self.note_dropped(&row.event);
            freed.push(row);
        }
    }

    fn note_dropped(&mut self, row: &PersistedEvent) {
        let seq = row.seq;
        self.dropped_through = Some(self.dropped_through.map_or(seq, |mark| mark.max(seq)));
        self.newest_dropped_ms = Some(
            self.newest_dropped_ms
                .map_or(row.timestamp_ms, |at| at.max(row.timestamp_ms)),
        );
        let selection = selection_of(row);
        if !self.dropped.contains_key(&selection) {
            self.marks += 1;
        }
        let marks = self.dropped.entry(selection).or_default();
        marks.any = marks.any.max(seq);
        if let Some(member_id) = &row.member_id {
            match marks.members.get_mut(member_id) {
                Some(mark) => *mark = (*mark).max(seq),
                None => {
                    marks.members.insert(member_id.clone(), seq);
                    self.marks += 1;
                }
            }
        }
        let event_type = event_type_of(row);
        match marks.event_types.get_mut(event_type) {
            Some(mark) => *mark = (*mark).max(seq),
            None => {
                marks.event_types.insert(event_type.to_string(), seq);
                self.marks += 1;
            }
        }
        if self.marks > 2 * DROP_MARKS_KEPT {
            self.forget_oldest_marks();
        }
    }

    /// Keep the newest [`DROP_MARKS_KEPT`] marks. A query that names what a
    /// forgotten mark was of is judged by `forgotten_through`, which is at
    /// or above every forgotten mark: it can be refused without a loss,
    /// never answered over one.
    fn forget_oldest_marks(&mut self) {
        let mut all: Vec<u64> = Vec::with_capacity(self.marks);
        for marks in self.dropped.values() {
            all.push(marks.any);
            all.extend(marks.members.values());
            all.extend(marks.event_types.values());
        }
        if all.len() <= DROP_MARKS_KEPT {
            self.marks = all.len();
            return;
        }
        let cut = all.len() - DROP_MARKS_KEPT;
        let (_, oldest_kept, _) = all.select_nth_unstable(cut);
        let oldest_kept = *oldest_kept;
        let mut forgotten = self.forgotten_through;
        let mut kept = 0;
        self.dropped.retain(|_, marks| {
            let mut keep = |mark: &u64| {
                if *mark < oldest_kept {
                    forgotten = Some(forgotten.map_or(*mark, |floor| floor.max(*mark)));
                    false
                } else {
                    kept += 1;
                    true
                }
            };
            marks.members.retain(|_, mark| keep(mark));
            marks.event_types.retain(|_, mark| keep(mark));
            // A selection's own mark is at or above each of its members'
            // and types': when it goes, they went.
            keep(&marks.any)
        });
        self.forgotten_through = forgotten;
        self.marks = kept;
    }

    /// The newest dropped row `query` could have selected, at most; `None`
    /// when it lost none.
    fn lost_through(&self, query: &EventQuery) -> Option<u64> {
        // A window that starts after the latest time a dropped row carries
        // holds no dropped row.
        if let (Some(since), Some(newest_dropped)) = (query.since_ms, self.newest_dropped_ms)
            && since > newest_dropped
        {
            return None;
        }
        let floor = self.forgotten_through;
        let selection: Selection = (query.mob_id.clone(), query.mob_incarnation);
        let Some(marks) = self.dropped.get(&selection) else {
            return floor;
        };
        let mut lost = marks.any;
        if let Some(member_id) = &query.member_id {
            lost = lost.min(marks.members.get(member_id).copied().or(floor)?);
        }
        if !query.event_types.is_empty() {
            let of_the_types = query
                .event_types
                .iter()
                .filter_map(|event_type| marks.event_types.get(event_type).copied().or(floor))
                .max()?;
            lost = lost.min(of_the_types);
        }
        Some(lost)
    }

    /// Why `query` is not answered, when it is not.
    fn refusal(
        &self,
        query: &EventQuery,
        options: EventQueryOptions,
    ) -> Option<EventLogCursorRefusal> {
        let earliest = self.rows.front().map_or(0, |row| row.event.seq);
        let latest = self.rows.back().map_or(0, |row| row.event.seq);
        // A query with no cursor, or with the cursor 0, claims to have seen
        // nothing: it is answered what the log holds, unless it asked for a
        // complete answer.
        match query.after_seq.filter(|after_seq| *after_seq >= 1) {
            Some(after_seq) => {
                if after_seq > latest {
                    return Some(EventLogCursorRefusal::cursor_ahead(
                        after_seq, earliest, latest,
                    ));
                }
                if self
                    .first_seq
                    .is_some_and(|first| after_seq < first.saturating_sub(1))
                {
                    // Before the first row this log ever held: the cursor
                    // is of another log, and the rows that log had after it
                    // are not here, whatever the query selects. The cursor
                    // one below the first row is the one a refusal names
                    // while nothing was dropped, and is answered.
                    return Some(EventLogCursorRefusal::history_trimmed(
                        after_seq, earliest, latest,
                    ));
                }
                if self.dropped_through.is_none_or(|mark| after_seq >= mark) {
                    // At or past every dropped row: nothing after it is
                    // missing, whatever the query selects.
                    return None;
                }
                self.lost_through(query)
                    .is_some_and(|lost| after_seq < lost)
                    .then(|| EventLogCursorRefusal::history_trimmed(after_seq, earliest, latest))
            }
            None => (options.require_complete && self.lost_through(query).is_some())
                .then(|| EventLogCursorRefusal::history_trimmed(0, earliest, latest)),
        }
    }
}

/// An event log kept in the memory of the process: the newest rows within
/// its [`EventLogRetention`], the newest row always.
///
/// **What it keeps.** Rows are kept in `seq` order. When an append takes the
/// log over a limit, the oldest rows are dropped until it is within both;
/// the newest row stays even when it alone is over the byte limit. The byte
/// limit counts each row as the process holds it (its fields, its strings
/// and its payload's JSON tree with the allocator's block headers), which
/// is several times the row's serialized size and a little under what the
/// allocator takes.
///
/// **Appending.** A row whose `id` the log holds is ignored, and so is a row
/// at or before the newest row dropped: an append can be sent again. An
/// append works on its own batch and on the rows it drops, and frees both
/// after it has let go of the lock. One engine sends its rows in rising
/// `seq` order; a row below the newest row held (a second engine feeding
/// the same store) is put in its place, which is the one append whose work
/// grows with the rows held.
///
/// **Querying.** A query selects by its mob and incarnation first, then by
/// `since_ms`, `until_ms`, `member_id`, `event_types` and `after_seq`, and
/// cuts to `limit`; it copies the rows it answers and no other, after it
/// has let go of the lock, so an append does not wait for a copy. While it
/// holds the lock it walks the rows after its cursor until `limit` rows
/// match, comparing each row with the query and copying none: a query that
/// matches little walks every row after its cursor, which the limits bound
/// and `unbounded` does not. The other filters of [`EventQuery`] are not
/// read.
///
/// **A reader behind the rows kept.** A query whose `after_seq` is 1 or more
/// is refused with an [`EventLogCursorRefusal`] when a row it could have
/// selected was dropped after its cursor, and when its cursor is past the
/// newest row. Which rows a query could have selected is tracked for each
/// mob and incarnation, and within it for each member and each event type:
/// the reader of a member that lost nothing is answered while another
/// member's rows are dropped. A query that names a member and event types
/// is judged by the two separately and can be refused although no row of
/// both was dropped; the tracking keeps a bounded number of entries and
/// falls back the same way, to a refusal. A query whose `since_ms` is after
/// the latest time any dropped row carries lost nothing. A query with no
/// `after_seq`, or with 0, is answered the rows the log holds; with
/// [`EventQueryOptions::require_complete`] it is refused when rows of its
/// selection were dropped.
///
/// **A cursor of another log.** A cursor more than one below the first row
/// this log ever held was not handed out by it: it is refused as one whose
/// rows are missing, whatever the query selects. (One below the first row
/// is what a refusal names while nothing was dropped, and is answered.)
///
/// **Reading on.** Every refusal names the same cursor to read on with
/// ([`EventLogCursorRefusal::resume_after_seq`]): one below the oldest row
/// held. A query with it is answered, unless further rows were dropped
/// since.
pub struct MemoryEventLogStore {
    retention: EventLogRetention,
    state: Mutex<State>,
}

impl MemoryEventLogStore {
    /// An empty log that keeps its rows within `retention`.
    #[must_use]
    pub fn new(retention: EventLogRetention) -> Self {
        Self {
            retention,
            state: Mutex::new(State::default()),
        }
    }

    /// The limits this log keeps its rows within.
    #[must_use]
    pub fn retention(&self) -> EventLogRetention {
        self.retention
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A poisoned lock means a holder panicked. Nothing under the lock
        // is meant to; the rows it left are whole, and a log that keeps
        // taking rows and answering is worth more than one that fails
        // every later call.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Panic while holding the log's lock, for a row that reads the log
    /// afterwards.
    #[cfg(test)]
    #[allow(clippy::panic)]
    pub(crate) fn panic_under_the_lock_in_tests(&self) {
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = self.state();
            panic!("a panic under the event log's lock, made by a test");
        }));
        assert!(panicked.is_err());
    }
}

impl Default for MemoryEventLogStore {
    /// A log with the default limits ([`EventLogRetention::default`]).
    fn default() -> Self {
        Self::new(EventLogRetention::default())
    }
}

/// What one heap block is counted as beyond its content.
const HEAP_BLOCK: u64 = 16;
/// What a row's entry in the index of held ids is counted as.
const ID_INDEX_ENTRY: u64 = 16;
/// A B-tree leaf of a JSON object: 11 keys, 11 values and a header.
const MAP_LEAF: u64 = (11 * (size_of::<String>() + size_of::<Value>()) + 16) as u64;
/// An inner B-tree node: a leaf and 12 child pointers.
const MAP_INNER: u64 = MAP_LEAF + (12 * size_of::<usize>()) as u64;

/// The bytes `row` is counted as: its struct, its strings and its payload
/// as the process holds them. An estimate of what the allocator takes, a
/// little under it.
fn row_bytes<'a>(row: &'a PersistedEvent, pending: &mut Vec<&'a Value>) -> u64 {
    let mut bytes =
        (size_of::<PersistedEvent>() + size_of::<Row>()) as u64 + 2 * HEAP_BLOCK + ID_INDEX_ENTRY;
    bytes += text_bytes(row.id.capacity());
    if let Some(member_id) = &row.member_id {
        bytes += text_bytes(member_id.capacity());
    }
    if let Some(mob_id) = &row.mob_id {
        bytes += text_bytes(mob_id.as_str().len());
    }
    match &row.event {
        UnifiedEvent::Agent {
            agent_id,
            event_type,
            payload,
        } => {
            bytes += text_bytes(agent_id.capacity()) + text_bytes(event_type.capacity());
            if let Some(payload) = payload {
                bytes += value_bytes(payload, pending);
            }
        }
        UnifiedEvent::Module(module) => {
            bytes += text_bytes(module.module.capacity())
                + text_bytes(module.event_type.capacity())
                + value_bytes(&module.payload, pending);
        }
    }
    bytes
}

fn text_bytes(capacity: usize) -> u64 {
    if capacity == 0 {
        0
    } else {
        capacity as u64 + HEAP_BLOCK
    }
}

/// The heap a JSON value holds beyond its own slot. Walked with a list, not
/// by recursion: a payload can nest deeply.
fn value_bytes<'a>(value: &'a Value, pending: &mut Vec<&'a Value>) -> u64 {
    let mut bytes = 0;
    pending.clear();
    pending.push(value);
    while let Some(value) = pending.pop() {
        match value {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(text) => bytes += text_bytes(text.capacity()),
            Value::Array(items) => {
                if items.capacity() > 0 {
                    bytes += (items.capacity() * size_of::<Value>()) as u64 + HEAP_BLOCK;
                }
                pending.extend(items);
            }
            Value::Object(entries) => {
                bytes += map_nodes_bytes(entries.len());
                for (key, value) in entries {
                    bytes += text_bytes(key.capacity());
                    pending.push(value);
                }
            }
        }
    }
    bytes
}

fn map_nodes_bytes(entries: usize) -> u64 {
    match entries {
        0 => 0,
        1..=11 => MAP_LEAF + HEAP_BLOCK,
        _ => {
            // The nodes of a B-tree filled by inserts are about two thirds
            // full.
            let leaves = entries.div_ceil(8) as u64;
            let inner = leaves.div_ceil(8);
            leaves * (MAP_LEAF + HEAP_BLOCK) + inner * (MAP_INNER + HEAP_BLOCK)
        }
    }
}

fn selection_of(row: &PersistedEvent) -> Selection {
    (
        row.mob_id
            .as_ref()
            .map(|mob_id| mob_id.as_str().to_string()),
        row.mob_incarnation,
    )
}

fn event_type_of(row: &PersistedEvent) -> &str {
    match &row.event {
        UnifiedEvent::Agent { event_type, .. } => event_type,
        UnifiedEvent::Module(module) => &module.event_type,
    }
}

/// Whether `row` is of `query`'s selection and passes its filters. The
/// query's mob and incarnation select first: a query that names a mob is
/// answered the rows that name it at that incarnation, a query that names
/// none the rows that name none.
fn row_matches(row: &PersistedEvent, query: &EventQuery) -> bool {
    row.mob_id.as_ref().map(meerkat_mob::MobId::as_str) == query.mob_id.as_deref()
        && row.mob_incarnation == query.mob_incarnation
        && query.since_ms.is_none_or(|since| row.timestamp_ms >= since)
        && query.until_ms.is_none_or(|until| row.timestamp_ms < until)
        && query
            .member_id
            .as_ref()
            .is_none_or(|member_id| row.member_id.as_ref() == Some(member_id))
        // A query's event types select among agent events and module
        // events alike, each by its own type.
        && (query.event_types.is_empty()
            || query
                .event_types
                .iter()
                .any(|asked| event_type_of(row) == asked))
}

impl EventLogStore for MemoryEventLogStore {
    fn append_batch(
        &self,
        events: Vec<PersistedEvent>,
    ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
        Box::pin(async move {
            // Counted before the lock is taken.
            let mut pending = Vec::new();
            let sizes: Vec<u64> = events
                .iter()
                .map(|event| row_bytes(event, &mut pending))
                .collect();
            drop(pending);
            let mut not_kept = Vec::new();
            let mut freed = Vec::new();
            {
                let mut state = self.state();
                for (event, bytes) in events.into_iter().zip(sizes) {
                    not_kept.extend(state.take(event, bytes));
                }
                state.trim(&self.retention, &mut freed);
            }
            // Freed after the lock is released: the rows that were not
            // kept, and the rows that were dropped.
            drop(not_kept);
            drop(freed);
            Ok(())
        })
    }

    fn query(
        &self,
        query: EventQuery,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>> {
        self.query_with_options(query, EventQueryOptions::default())
    }

    fn query_with_options(
        &self,
        query: EventQuery,
        options: EventQueryOptions,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>> {
        Box::pin(async move {
            let selected: Vec<Arc<PersistedEvent>> = {
                let state = self.state();
                if let Some(refusal) = state.refusal(&query, options) {
                    return Err(Box::new(refusal) as EventLogError);
                }
                let from = query.after_seq.map_or(0, |after_seq| {
                    state.rows.partition_point(|row| row.event.seq <= after_seq)
                });
                state
                    .rows
                    .range(from..)
                    .filter(|row| row_matches(&row.event, &query))
                    .take(query.limit.unwrap_or(usize::MAX))
                    .map(|row| Arc::clone(&row.event))
                    .collect()
            };
            // Copied after the lock is released: an append waits for no
            // copy.
            #[cfg(test)]
            in_tests::before_copy(selected.len());
            Ok(selected
                .iter()
                .map(|row| PersistedEvent::clone(row))
                .collect())
        })
    }
}

/// Seams for the rows that read what a query copies and when.
#[cfg(test)]
pub(crate) mod in_tests {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static ROWS_COPIED: Cell<usize> = const { Cell::new(0) };
        static BEFORE_COPY: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    /// The rows the queries of this thread copied out of a store so far.
    pub(crate) fn rows_copied() -> usize {
        ROWS_COPIED.with(Cell::get)
    }

    /// Run `hook` once, in the next query of this thread, after the query
    /// has selected its rows and before it copies them.
    pub(crate) fn before_next_copy(hook: impl FnMut() + 'static) {
        BEFORE_COPY.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub(super) fn before_copy(rows: usize) {
        ROWS_COPIED.with(|copied| copied.set(copied.get() + rows));
        let hook = BEFORE_COPY.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            hook();
        }
    }
}
