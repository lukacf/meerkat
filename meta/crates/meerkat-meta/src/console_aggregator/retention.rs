//! Retention of the console log by age.
//!
//! A host may declare how long its console log keeps the frames retention
//! removes ([`ConsoleLogRetention`]). A log whose host declares nothing keeps
//! every frame, as it always did.
//!
//! # What goes, and when
//!
//! One rule says what a run may remove ([`retention_keeps`]): a frame of a
//! kind this release names as removable (the live agent events, the
//! transcript rows and snapshots the console reads from a session's
//! history, the console's update and gap markers, a temporary member's
//! spawn and retirement, the records of a member's kickoff, memory events).
//! Every other frame stays, however old: the frames a person looks back for
//! (a send record, a private reply, an agent lifecycle record, an app
//! locator and the record of each earlier run), and every frame of a kind
//! this release does not name. A later release may write a frame it wants
//! kept; a gateway of this release that is started over its log with a
//! retention still declared removes none of them. The newest frame of each
//! mob the gateway hosts beside its own stays too, so the end of that mob's
//! cursors never moves back.
//!
//! A run removes from the old end of the log. It walks the frames in the
//! order they were stored, steps over the kept ones, removes each removable
//! frame that is older than the retention, and stops at the first removable
//! frame that is not. So a frame is removed once it, and every removable
//! frame stored before it, is older than the retention. A frame's time is
//! never later than the moment it was stored, so a removable frame is gone
//! at the first run after one retention since it was stored, and never
//! earlier than one retention after its own time. A transcript row stored
//! late with an older time stays up to one retention after it was stored.
//!
//! The walk needs no index on the frames' time and reads nothing of what
//! stays: a run's work is in proportion to what it removes. A frame stamped
//! later than the run's time does not hold the walk: it is stepped over and
//! looked at again by the next run. That is no guard on the host's clock,
//! which is what the retention reads.
//!
//! The session-history projection holds itself to the same cutoff
//! ([`history_cutoff_ms`]), so a transcript row a run removed is not stored
//! again. A step that removes frames replaces the log's prefix witness
//! ([`ConsoleLogStore::history_prefix_revision`]): a pass keeps a reading
//! of a member's frames between two passes (the last snapshot of each kind
//! among it), and a reading that outlived the frames it names would answer
//! for frames that are gone. The next pass of each session therefore reads
//! that member's frames once from the first that is left.
//!
//! # The record of a run
//!
//! A run that removes anything leaves one frame of the kind
//! [`CONSOLE_LOG_PRUNED_FRAME_KIND`] under the console's own identity, with
//! how many frames of which kind went, up to which time, and the cursor the
//! next run walks on after. It is written in the transaction that removes,
//! so its counts are exact. The next start reads the newest record and
//! walks on from its cursor instead of from the old end. A clear of the
//! timeline sends the next run back to the old end: a log may give its
//! cursors out again after a clear, so the cursor a run kept names no frame
//! of the log that follows. A step of a run and a clear take turns on the
//! log, so a run that a clear overtakes makes no further step: one made
//! there would take frames by a cursor that is gone and leave the run's
//! record with a cursor that a later start would walk on from, past frames
//! no run has looked at. A clear made on the store directly, past the
//! console, is not seen by a run in flight.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::store::{ConsoleLogResult, ConsoleLogStore};
use super::types::{
    ConsoleCursor, ConsoleFrame, ConsoleFrameSourceKind, ConsoleTimelineEvent, ConsoleTimelineMode,
    ConsoleTimelineWindowQuery,
};
use super::{AggregatorInner, MetaConsoleAggregator};

/// The frame kind of the record a retention run leaves in the log.
pub const CONSOLE_LOG_PRUNED_FRAME_KIND: &str = "console_log_pruned";

/// The frame kind of a console send's record. A transcript row of what a
/// person wrote, and the live event of it, have the same kind and are no
/// send record: the record is the frame the send wrote
/// ([`ConsoleFrameSourceKind::Send`]).
pub(super) const SEND_RECORD_FRAME_KIND: &str = "user_input";

/// The frame kinds of the console's own making that retention removes once
/// they are old. With the agent event kinds this release names
/// ([`meerkat_contracts::KNOWN_AGENT_EVENT_TYPES`]) and a frame of the send
/// record's kind that no send wrote, these are the removable frames
/// ([`retention_keeps_kind`]). A frame of any other kind stays: the kinds
/// retention keeps by name (a private reply, an agent lifecycle record, an
/// app locator, the record of a run) are simply not here, and neither is a
/// kind this release does not know.
const REMOVABLE_CONSOLE_FRAME_KINDS: [&str; 29] = [
    // Rows the session-history projection writes under a kind of its own.
    "assistant_message",
    "assistant_image",
    "system_notice",
    // The two history snapshots: each is replaced by the next.
    "runtime_notice_snapshot",
    "assistant_history_snapshot",
    // Update markers and gap markers.
    "frame_updated",
    "replay_unavailable",
    // What the console adds to a turn's rows.
    "interaction_started",
    "message_delivery_failed",
    // The spawn and the retirement of a temporary member.
    "member_spawned",
    "member_retired",
    // The records of a member's kickoff
    // (`crate::unified_runtime::member_kickoff_frame`).
    "member_kickoff_updated",
    // Memory events (`crate::memory::events`).
    "memory.conflict.signal",
    "memory.write.quarantined",
    "memory.taint.transition",
    "memory.record.promoted",
    "memory.promotion.pending_gate",
    "memory.dream.started",
    "memory.dream.completed",
    "memory.dream.skipped",
    "memory.quarantine.verdict",
    "memory.quarantine.release_blocked",
    "memory.budget.denied",
    "memory.harvest.completed",
    "memory.distill.timed_out",
    "memory.hygiene.proposed",
    "memory.hygiene.applied",
    "memory.hygiene.blocked",
    "memory.hygiene.skipped",
];

/// The version of the rule that says what retention removes
/// ([`retention_keeps`]). A run's record names the rule its walk went by:
/// a start walks on from a record's cursor only when the record names this
/// rule. A release that names more kinds as removable raises it, and so
/// walks the old end again: the frames of those kinds that earlier walks
/// stepped over lie before every recorded cursor.
///
/// Rule 2 names the records of a member's kickoff as removable. No release
/// before it wrote a frame of that kind, so the walk it starts over finds
/// one only in a log that a release with rule 2 wrote and a release with
/// rule 1 then walked.
const KEEP_RULE: u64 = 2;

/// The most frames one step of a run removes: one transaction of the log.
const RETENTION_STEP_FRAMES: usize = 1_000;

/// How many frames a step walks for each frame it may remove: a step over a
/// long run of kept frames ends and says that more remains.
const WALKED_PER_REMOVED: usize = 16;

/// The shortest pause between two steps of one run. A pause is as long as
/// the step before it took and never shorter than this, so the log is free
/// for every other writer and reader for at least half of a run.
const RETENTION_STEP_PAUSE: Duration = Duration::from_millis(10);

/// How often a launch that removes runs its retention.
const RETENTION_RUN_INTERVAL: Duration = Duration::from_hours(1);

/// The runtime key of a run's record on a console with no registered
/// runtime.
const UNREGISTERED_RUNTIME_KEY: &str = "console-log";

/// How many of the console's own newest frames a start reads to find the
/// newest record of a run.
const RECORD_SEARCH_FRAMES: usize = 200;

/// How long a console log keeps the frames retention removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleLogRetention {
    retention_ms: u64,
}

impl ConsoleLogRetention {
    /// The shortest retention a host may declare: one hour.
    pub const MIN_RETENTION_MS: u64 = 60 * 60 * 1_000;

    /// A retention of `retention_ms` milliseconds. One below
    /// [`Self::MIN_RETENTION_MS`] is refused.
    pub fn from_millis(retention_ms: u64) -> Result<Self, ConsoleLogRetentionError> {
        if retention_ms < Self::MIN_RETENTION_MS {
            return Err(ConsoleLogRetentionError::BelowMinimum {
                retention_ms,
                minimum_ms: Self::MIN_RETENTION_MS,
            });
        }
        Ok(Self { retention_ms })
    }

    /// The retention a launch declares with its `console_log` object, the
    /// one a gateway takes under the name `path`
    /// (`runtime_options.console_log` of `rpc_gateway`, `console_log` of
    /// `meta_gateway`): `{"retention_ms": N}`. An object that names no
    /// retention declares none. A value that is no object, a member the
    /// gateway does not know, a retention that is no whole number of
    /// milliseconds and one below [`Self::MIN_RETENTION_MS`] are refused,
    /// each in words that name `path`.
    pub fn from_launch_options(value: &Value, path: &str) -> Result<Option<Self>, String> {
        let Some(options) = value.as_object() else {
            return Err(format!("{path} must be a JSON object"));
        };
        let unknown: Vec<&str> = options
            .keys()
            .map(String::as_str)
            .filter(|key| *key != "retention_ms")
            .collect();
        if !unknown.is_empty() {
            return Err(format!("unsupported {path} fields: {}", unknown.join(", ")));
        }
        let Some(retention_ms) = options.get("retention_ms") else {
            return Ok(None);
        };
        let Some(retention_ms) = retention_ms.as_u64() else {
            return Err(format!(
                "{path}.retention_ms must be a whole number of milliseconds"
            ));
        };
        Self::from_millis(retention_ms).map(Some).map_err(|_| {
            format!(
                "{path}.retention_ms must be at least {} (one hour)",
                Self::MIN_RETENTION_MS
            )
        })
    }

    /// The retention in milliseconds.
    #[must_use]
    pub const fn retention_ms(self) -> u64 {
        self.retention_ms
    }

    /// The time before which a frame is older than this retention at
    /// `now_ms`.
    #[must_use]
    pub const fn cutoff_ms(self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.retention_ms)
    }
}

/// Why a console log retention was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConsoleLogRetentionError {
    /// The retention is shorter than the shortest a host may declare.
    BelowMinimum { retention_ms: u64, minimum_ms: u64 },
}

impl std::fmt::Display for ConsoleLogRetentionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BelowMinimum {
                retention_ms,
                minimum_ms,
            } => write!(
                f,
                "a console log retention is at least {minimum_ms} ms; {retention_ms} ms was \
                 declared"
            ),
        }
    }
}

impl std::error::Error for ConsoleLogRetentionError {}

/// Whether a launch removes what its console log's retention names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConsoleLogRetentionMode {
    /// The launch speaks for its composition: its runs remove.
    Remove,
    /// A candidate launch: its one run removes nothing. It reads the old
    /// end of the log once and counts what the first step of the
    /// authoritative launch's run will remove.
    CensusOnly,
}

/// The record a retention run writes its counts into: one frame of the kind
/// [`CONSOLE_LOG_PRUNED_FRAME_KIND`] under the console's own identity,
/// written in the same transaction as the run's removals.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleLogPruneMarker {
    /// The key of the run's one record: every step of a run names the same.
    pub dedupe_key: String,
    /// The runtime key the record is stored under.
    pub runtime_key: String,
    /// The time the record is stamped with.
    pub timestamp_ms: u64,
    /// The retention the run applies.
    pub retention_ms: u64,
}

impl ConsoleLogPruneMarker {
    /// The record under `dedupe_key`, stored under `runtime_key` and stamped
    /// `timestamp_ms`, of a run that applies a retention of `retention_ms`.
    #[must_use]
    pub fn new(
        dedupe_key: impl Into<String>,
        runtime_key: impl Into<String>,
        timestamp_ms: u64,
        retention_ms: u64,
    ) -> Self {
        Self {
            dedupe_key: dedupe_key.into(),
            runtime_key: runtime_key.into(),
            timestamp_ms,
            retention_ms,
        }
    }
}

/// One step of a retention run over a console log
/// ([`ConsoleLogStore::remove_frames_older_than`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleLogPrune {
    /// A frame stamped before this time is older than the retention.
    pub cutoff_ms: u64,
    /// The time of the run. A frame stamped later is stepped over and left
    /// for a later run.
    pub now_ms: u64,
    /// The step removes (or, for a census, counts) at most this many frames.
    pub limit: usize,
    /// The step walks on after this cursor
    /// ([`ConsoleLogPruned::walked_to`] of the step before it). None walks
    /// from the old end.
    pub after: Option<ConsoleCursor>,
    /// Set once a step of the run stepped over a frame stamped later than
    /// the run's time ([`ConsoleLogPruned::held`]): the cursor before the
    /// first such frame. The cursor the next run walks on after stays
    /// there, whatever this step walks.
    pub held_at: Option<ConsoleCursor>,
    /// The run's record, for a step that removes. A step without one is a
    /// census: it removes nothing and counts what a removal would take.
    pub marker: Option<ConsoleLogPruneMarker>,
}

impl ConsoleLogPrune {
    /// A step of a run at `now_ms` that removes at most `limit` frames older
    /// than `cutoff_ms` from the old end and writes its counts into `marker`.
    #[must_use]
    pub fn removal(
        cutoff_ms: u64,
        now_ms: u64,
        limit: usize,
        marker: ConsoleLogPruneMarker,
    ) -> Self {
        Self {
            cutoff_ms,
            now_ms,
            limit,
            after: None,
            held_at: None,
            marker: Some(marker),
        }
    }

    /// A step that removes nothing and counts at most `limit` frames a
    /// removal at `cutoff_ms` would take.
    #[must_use]
    pub fn census(cutoff_ms: u64, now_ms: u64, limit: usize) -> Self {
        Self {
            cutoff_ms,
            now_ms,
            limit,
            after: None,
            held_at: None,
            marker: None,
        }
    }

    /// The step that follows `done` in the same run: it walks on after the
    /// cursor `done` ended at, and holds what `done` held.
    #[must_use]
    pub fn following(mut self, done: &ConsoleLogPruned) -> Self {
        if done.walked_to.is_some() {
            self.after.clone_from(&done.walked_to);
        }
        if done.held {
            self.held_at.clone_from(&done.walked_through);
        }
        self
    }

    /// The step, walking on after `after`: the cursor a run's record holds
    /// ([`ConsoleLogPruned::walked_through`] of the run before it).
    #[must_use]
    pub fn after(mut self, after: Option<ConsoleCursor>) -> Self {
        self.after = after;
        self
    }

    /// The most frames the step walks.
    pub(super) fn walk_limit(&self) -> usize {
        self.limit.saturating_mul(WALKED_PER_REMOVED).max(1)
    }
}

/// What one step of a retention run did.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct ConsoleLogPruned {
    /// Frames the step removed (a census: frames a removal would take).
    pub removed: u64,
    /// The same count by frame kind.
    pub removed_by_kind: BTreeMap<String, u64>,
    /// The step ended on its limit: another step
    /// ([`ConsoleLogPrune::following`]) finds more.
    pub more: bool,
    /// The cursor of the last frame the step looked at: the next step of
    /// the run walks on after it. None when the step looked at no frame.
    pub walked_to: Option<ConsoleCursor>,
    /// The cursor the next run walks on after: every frame at or before it
    /// was removed or is kept. It is the cursor the walk ended at, unless
    /// the run stepped over a frame stamped later than its time: then it
    /// stays before the first such frame ([`Self::held`]).
    pub walked_through: Option<ConsoleCursor>,
    /// The run stepped over a frame stamped later than its time, in this
    /// step or an earlier one: [`Self::walked_through`] moves no further in
    /// this run.
    pub held: bool,
    /// The run's record as the log holds it after the step. None for a
    /// census and for a run that has removed nothing.
    pub marker: Option<ConsoleFrame>,
}

/// What one retention run did.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ConsoleLogRetentionRun {
    /// A frame stamped before this time was older than the retention.
    pub cutoff_ms: u64,
    /// Frames the run removed: none on a candidate launch.
    pub removed: u64,
    /// The same count by frame kind.
    pub removed_by_kind: BTreeMap<String, u64>,
    /// The run's record in the log. None when the run removed nothing, and
    /// when a clear of the timeline ended the run: its record went with the
    /// log.
    pub marker: Option<ConsoleFrame>,
    /// A candidate launch's count of the frames the first step of the
    /// authoritative launch's run will remove: its census is that one step
    /// and no more. None on a launch that removes.
    pub would_remove: Option<u64>,
    /// A candidate launch's census ended on its limit: further frames would
    /// go after the ones it counted. False on a launch that removes.
    pub would_remove_more: bool,
}

/// Whether retention keeps `frame` however old it is. A run removes only a
/// frame of a kind this release names as removable: a live agent event, a
/// transcript row or a snapshot the console read from a session's history,
/// an update or gap marker, a temporary member's spawn or retirement, a
/// record of a member's kickoff, a memory event. Every other frame is kept: a send record, a private
/// reply, an agent lifecycle record, an app locator, the record of a
/// retention run, and a frame of any kind this release does not name.
///
/// A store keeps one more frame, which this rule does not see: the newest
/// frame of each mob beside the default one
/// ([`ConsoleLogStore::remove_frames_older_than`]).
#[must_use]
pub fn retention_keeps(frame: &ConsoleFrame) -> bool {
    retention_keeps_kind(&frame.kind, Some(&frame.source.kind))
}

/// [`retention_keeps`] by a frame's kind and what wrote it. Only a frame of
/// the send record's kind is decided by what wrote it, so a store reads the
/// source of no other frame and passes None for it. Such a frame is
/// removable when the live event stream or the session-history projection
/// wrote it, and kept otherwise: the send's own record, and a frame whose
/// source is not given or is none this release knows.
pub(super) fn retention_keeps_kind(kind: &str, source: Option<&ConsoleFrameSourceKind>) -> bool {
    if kind == SEND_RECORD_FRAME_KIND {
        return !matches!(
            source,
            Some(ConsoleFrameSourceKind::ConsoleEvent | ConsoleFrameSourceKind::SessionHistory)
        );
    }
    !(REMOVABLE_CONSOLE_FRAME_KINDS.contains(&kind)
        || meerkat_contracts::KNOWN_AGENT_EVENT_TYPES.contains(&kind))
}

/// One frame as the walk of a step sees it.
pub(super) struct WalkedFrame<'a> {
    pub(super) seq: u64,
    pub(super) timestamp_ms: u64,
    pub(super) kind: &'a str,
    pub(super) kept: bool,
}

/// What the walk of one step decided.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Walk {
    /// The cursor and the kind of each frame the step removes, oldest first.
    pub(super) remove: Vec<(u64, String)>,
    /// The cursor of the last frame the walk looked at
    /// ([`ConsoleLogPruned::walked_to`]).
    pub(super) walked_to: Option<u64>,
    /// The cursor before the first frame stamped later than the run's time
    /// that the walk stepped over.
    pub(super) held_before: Option<u64>,
    /// The walk ended on a limit ([`ConsoleLogPruned::more`]).
    pub(super) more: bool,
    /// How many frames the walk has gone past.
    looked_at: usize,
}

impl Walk {
    /// Look at the next frame of the log, in the order the frames were
    /// stored. False: the walk ends before this frame, and no further frame
    /// is read for it.
    pub(super) fn look(&mut self, frame: &WalkedFrame<'_>, prune: &ConsoleLogPrune) -> bool {
        if self.looked_at == prune.walk_limit() {
            self.more = true;
            return false;
        }
        if !frame.kept {
            if frame.timestamp_ms > prune.now_ms {
                // Stepped over: the next run begins before it and looks at
                // it again.
                self.held_before.get_or_insert(frame.seq.saturating_sub(1));
            } else if frame.timestamp_ms >= prune.cutoff_ms {
                // The first removable frame that is not yet old: the walk
                // ends before it, whatever lies behind it.
                return false;
            } else if self.remove.len() == prune.limit {
                self.more = true;
                return false;
            } else {
                self.remove.push((frame.seq, frame.kind.to_string()));
            }
        }
        self.walked_to = Some(frame.seq);
        self.looked_at += 1;
        true
    }

    /// The cursor the next run walks on after, and whether it is held
    /// ([`ConsoleLogPruned::walked_through`], [`ConsoleLogPruned::held`]).
    pub(super) fn walked_through(&self, prune: &ConsoleLogPrune) -> (Option<ConsoleCursor>, bool) {
        if let Some(held_at) = &prune.held_at {
            return (Some(held_at.clone()), true);
        }
        if let Some(held_before) = self.held_before {
            return (Some(ConsoleCursor::from_seq(held_before)), true);
        }
        (
            self.walked_to
                .map(ConsoleCursor::from_seq)
                .or_else(|| prune.after.clone()),
            false,
        )
    }

    /// What the step answers, before its record is known.
    pub(super) fn pruned(&self, prune: &ConsoleLogPrune) -> ConsoleLogPruned {
        let (walked_through, held) = self.walked_through(prune);
        let mut removed_by_kind: BTreeMap<String, u64> = BTreeMap::new();
        for (_, kind) in &self.remove {
            *removed_by_kind.entry(kind.clone()).or_default() += 1;
        }
        ConsoleLogPruned {
            removed: self.remove.len() as u64,
            removed_by_kind,
            more: self.more,
            walked_to: self.walked_to.map(ConsoleCursor::from_seq),
            walked_through,
            held,
            marker: None,
        }
    }
}

/// Walk `frames`, the log's frames after the step's cursor in the order they
/// were stored, and decide the step ([`Walk::look`]). Both bundled stores
/// decide by this one walk; it takes no frame from `frames` past the one it
/// ends before.
pub(super) fn walk_old_end<'a>(
    frames: impl Iterator<Item = WalkedFrame<'a>>,
    prune: &ConsoleLogPrune,
) -> Walk {
    let mut walk = Walk::default();
    for frame in frames {
        if !walk.look(&frame, prune) {
            break;
        }
    }
    walk
}

/// The payload of a run's record after the step `walk` decided, added to
/// what `earlier` steps of the run wrote.
pub(super) fn marker_payload(
    earlier: Option<&Value>,
    prune: &ConsoleLogPrune,
    retention_ms: u64,
    walk: &Walk,
) -> Value {
    let mut removed = earlier
        .and_then(|payload| payload.get("removed"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut by_kind: BTreeMap<String, u64> = earlier
        .and_then(|payload| payload.get("removed_by_kind"))
        .and_then(Value::as_object)
        .map(|kinds| {
            kinds
                .iter()
                .filter_map(|(kind, count)| Some((kind.clone(), count.as_u64()?)))
                .collect()
        })
        .unwrap_or_default();
    for (_, kind) in &walk.remove {
        removed = removed.saturating_add(1);
        *by_kind.entry(kind.clone()).or_default() += 1;
    }
    let (walked_through, _) = walk.walked_through(prune);
    json!({
        "removed": removed,
        "removed_by_kind": by_kind,
        "through_ms": prune.cutoff_ms,
        "retention_ms": retention_ms,
        "more": walk.more,
        "walked_through": walked_through,
        "keep_rule": KEEP_RULE,
    })
}

/// A console's declared retention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Declared {
    retention: ConsoleLogRetention,
    mode: ConsoleLogRetentionMode,
}

/// Where the next run of a process begins its walk.
#[derive(Debug, Clone, Default)]
enum WalkStart {
    /// No run of this process has walked yet: the newest record in the log
    /// says where ([`recorded_walk`]).
    #[default]
    Recorded,
    /// After this cursor, as the last run of this process left it. None:
    /// from the old end.
    After(Option<ConsoleCursor>),
}

/// The retention state of one console log, shared by the canonical
/// projector and its policy views.
#[derive(Debug, Default)]
pub(super) struct LogRetentionState {
    declared: std::sync::RwLock<Option<Declared>>,
    walk_start: std::sync::Mutex<WalkStart>,
    /// How many times this console's timeline was cleared
    /// ([`Self::log_cleared`]). Changed and read with `walk_start` held.
    clears: std::sync::atomic::AtomicU64,
    /// One run at a time.
    run: tokio::sync::Mutex<()>,
    /// A step of a run and a clear of the timeline take turns
    /// ([`Self::turn`]).
    turn: tokio::sync::Mutex<()>,
    /// The runs of this console log were spawned
    /// ([`MetaConsoleAggregator::spawn_log_retention_runs`]).
    runs_spawned: std::sync::atomic::AtomicBool,
}

impl LogRetentionState {
    fn declared(&self) -> Option<Declared> {
        *self
            .declared
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn walk_start(&self) -> WalkStart {
        self.walk_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// How many times this console's timeline was cleared: a run notes the
    /// count when it begins ([`Self::keep_walk_start`]).
    pub(super) fn clears(&self) -> u64 {
        self.clears.load(std::sync::atomic::Ordering::Acquire)
    }

    /// The turn a step of a run and a clear of the timeline take on the
    /// log. The clear holds it while it counts itself
    /// ([`Self::log_cleared`]) and then empties the log; a step holds it
    /// while it looks at that count and then removes. So a step is made
    /// wholly before a clear, on the log as it was, or it finds the count
    /// moved and is not made: a run that a clear overtook touches nothing
    /// of the log that follows. The count comes first, so that a clear
    /// which fails or is dropped part-way has ended that run all the same.
    pub(super) async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    /// The timeline is cleared: said by the clear, with the turn held
    /// ([`Self::turn`]), before it empties the log. No cursor a run kept
    /// names a frame of the log that follows (a log may give its cursors
    /// out again after a clear), so the next run walks from the old end,
    /// and a run in flight makes no further step and keeps nothing more
    /// ([`Self::keep_walk_start`]).
    pub(super) fn log_cleared(&self) {
        let mut walk_start = self
            .walk_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.clears
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *walk_start = WalkStart::After(None);
    }

    /// Keep the cursor a run walked through, for a run that noted `clears`
    /// when it began. A run that began before a clear of the timeline keeps
    /// nothing and is told to end (`false`): what it walked names no frame
    /// of the log that follows, and the walk's start is the clear's.
    pub(super) fn keep_walk_start(&self, clears: u64, after: Option<ConsoleCursor>) -> bool {
        let mut walk_start = self
            .walk_start
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.clears() != clears {
            return false;
        }
        *walk_start = WalkStart::After(after);
        true
    }

    /// Whether the next run walks from the old end of the log.
    #[cfg(test)]
    pub(super) fn next_walk_begins_at_the_old_end(&self) -> bool {
        matches!(self.walk_start(), WalkStart::After(None))
    }
}

/// The time before which the session-history projection stores no removable
/// transcript row at `now_ms`: the cutoff of the declared retention, on a
/// launch that removes and on a candidate launch alike. None when the log
/// declares no retention.
pub(super) fn history_cutoff_ms(inner: &AggregatorInner, now_ms: u64) -> Option<u64> {
    inner
        .log_retention
        .declared()
        .map(|declared| declared.retention.cutoff_ms(now_ms))
}

/// The cursor the newest record of a run says the next run walks on after,
/// when the record was written under this release's rule of what is kept
/// and the log still holds frames up to that cursor. None when the log
/// holds no such record, or one whose cursor lies past the log's newest
/// frame (a log that was replaced): the walk then begins at the old end.
async fn recorded_walk(store: &dyn ConsoleLogStore) -> Option<ConsoleCursor> {
    let page = store
        .query_windowed_frames(ConsoleTimelineWindowQuery {
            identity: Some(crate::console_contracts::CONSOLE_GAP_IDENTITY.to_string()),
            mode: ConsoleTimelineMode::Recent,
            limit: RECORD_SEARCH_FRAMES,
            ..Default::default()
        })
        .await
        .ok()?;
    let walked_through = page
        .frames
        .iter()
        .filter(|frame| {
            frame.kind == CONSOLE_LOG_PRUNED_FRAME_KIND
                && frame.payload.get("keep_rule").and_then(Value::as_u64) == Some(KEEP_RULE)
        })
        .filter_map(|frame| {
            let cursor = frame.payload.get("walked_through")?.as_str()?;
            ConsoleCursor::from(cursor).seq()
        })
        .max()?;
    let newest = store.latest_cursor().await.ok()??.seq()?;
    (walked_through <= newest).then(|| ConsoleCursor::from_seq(walked_through))
}

impl MetaConsoleAggregator {
    /// Declare the retention of this console's log: a host fact, given once
    /// when the runtime is composed. `mode` says whether this launch removes
    /// ([`ConsoleLogRetentionMode::Remove`]) or only counts
    /// ([`ConsoleLogRetentionMode::CensusOnly`], a candidate launch). A log
    /// store that cannot remove frames by age
    /// ([`ConsoleLogStore::supports_removal_by_age`]) refuses the
    /// declaration, and so does a second declaration that differs from the
    /// first.
    pub fn declare_log_retention(
        &self,
        retention: ConsoleLogRetention,
        mode: ConsoleLogRetentionMode,
    ) -> ConsoleLogResult<()> {
        let declared = Declared { retention, mode };
        let mut slot = self
            .inner
            .log_retention
            .declared
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(earlier) = *slot {
            if earlier == declared {
                return Ok(());
            }
            return Err(std::io::Error::other(
                "this console log already declares another retention",
            )
            .into());
        }
        // A host does not run with a retention that removes nothing.
        if !self.inner.store.supports_removal_by_age() {
            return Err(std::io::Error::other(
                "this console log store does not remove frames by age: a retention cannot be \
                 declared over it",
            )
            .into());
        }
        *slot = Some(declared);
        Ok(())
    }

    /// The retention this console's log was declared with, if any.
    #[must_use]
    pub fn log_retention(&self) -> Option<ConsoleLogRetention> {
        self.inner
            .log_retention
            .declared()
            .map(|declared| declared.retention)
    }

    /// One retention run at `now_ms`: every step, until the walk stops at a
    /// frame that is not yet old or at the end of the log. None when the log
    /// declares no retention.
    pub async fn run_log_retention(
        &self,
        now_ms: u64,
    ) -> ConsoleLogResult<Option<ConsoleLogRetentionRun>> {
        let state = Arc::clone(&self.inner.log_retention);
        let Some(declared) = state.declared() else {
            return Ok(None);
        };
        let _one_run = state.run.lock().await;
        let store = self.inner.store.as_ref();
        let cutoff_ms = declared.retention.cutoff_ms(now_ms);
        // Noted before the walk's start is read: a clear of the timeline
        // after this ends the run and keeps the walk's start for itself.
        let clears = state.clears();
        let start = match state.walk_start() {
            WalkStart::After(after) => after,
            WalkStart::Recorded => recorded_walk(store).await,
        };
        let mut run = ConsoleLogRetentionRun {
            cutoff_ms,
            removed: 0,
            removed_by_kind: BTreeMap::new(),
            marker: None,
            would_remove: None,
            would_remove_more: false,
        };
        let removes = declared.mode == ConsoleLogRetentionMode::Remove;
        let first = if removes {
            let runtime_key = self.retention_record_runtime_key();
            // One record per run: the key holds the run's time and a value
            // of its own, so two runs never write into one record.
            ConsoleLogPrune::removal(
                cutoff_ms,
                now_ms,
                RETENTION_STEP_FRAMES,
                ConsoleLogPruneMarker::new(
                    format!(
                        "console-log-pruned:{runtime_key}:{now_ms}:{}",
                        uuid::Uuid::new_v4()
                    ),
                    runtime_key,
                    now_ms,
                    declared.retention.retention_ms(),
                ),
            )
        } else {
            ConsoleLogPrune::census(cutoff_ms, now_ms, RETENTION_STEP_FRAMES)
        };
        let mut step = first.after(start);
        loop {
            // The step's own time, on the runtime's clock: the pause that
            // follows is as long.
            let began = tokio::time::Instant::now();
            let done = {
                // A step and a clear of the timeline take turns. A run that
                // a clear overtook ends here, before it touches the log
                // that follows: it would walk on after a cursor of a log
                // that is gone, and the record it left there would send a
                // later start past frames no run has looked at.
                let _turn = state.turn().await;
                if state.clears() != clears {
                    // The record of its steps before the clear went with
                    // the log.
                    run.marker = None;
                    break;
                }
                store.remove_frames_older_than(&step).await?
            };
            let took = began.elapsed();
            if !removes {
                // A candidate launch reads the old end once: its census is
                // this one step, however long the log.
                run.would_remove = Some(done.removed);
                run.would_remove_more = done.more;
                break;
            }
            run.removed = run.removed.saturating_add(done.removed);
            for (kind, count) in &done.removed_by_kind {
                *run.removed_by_kind.entry(kind.clone()).or_default() += count;
            }
            if done.marker.is_some() {
                run.marker.clone_from(&done.marker);
            }
            if !state.keep_walk_start(clears, done.walked_through.clone()) {
                // The timeline was cleared under the run: what it walked
                // names no frame of the log that follows, and its record
                // went with the log.
                run.marker = None;
                break;
            }
            if !done.more {
                break;
            }
            if done.walked_to.is_none() {
                // A step that says more remains and looked at no frame
                // would be asked the same again.
                tracing::warn!(
                    "console log retention: a step ended on its limit without looking at a \
                     frame; the run ends here"
                );
                break;
            }
            step = step.following(&done);
            // Every other reader and writer of the log has it for at least
            // as long as the step held it: half of a run, however slow the
            // disk under the log.
            tokio::time::sleep(took.max(RETENTION_STEP_PAUSE)).await;
        }
        if removes {
            if let Some(record) = &run.marker {
                tracing::info!(
                    removed = run.removed,
                    through_ms = cutoff_ms,
                    retention_ms = declared.retention.retention_ms(),
                    "console log retention removed frames older than the retention"
                );
                let _ = self
                    .inner
                    .projection_owner
                    .as_deref()
                    .unwrap_or(&self.inner)
                    .event_tx
                    .send(ConsoleTimelineEvent::ConsoleFrame {
                        frame: record.clone(),
                    });
            }
        } else {
            // One line, at the level of the other censuses of a candidate
            // launch.
            tracing::warn!(
                would_remove = run.would_remove.unwrap_or(0),
                more = run.would_remove_more,
                through_ms = cutoff_ms,
                retention_ms = declared.retention.retention_ms(),
                "candidate launch census: the console log retention removes nothing here; the \
                 authoritative launch will remove these frames in the first step of its run, \
                 and further frames after them where more is true"
            );
        }
        Ok(Some(run))
    }

    /// The runtime key a run's record is stored under: the first runtime
    /// registered for the default mob, so the record is read where that
    /// runtime's own frames are.
    fn retention_record_runtime_key(&self) -> String {
        let owner = self
            .inner
            .projection_owner
            .as_deref()
            .unwrap_or(&self.inner);
        owner
            .runtimes
            .read()
            .ok()
            .and_then(|runtimes| runtimes.keys().next().cloned())
            .unwrap_or_else(|| UNREGISTERED_RUNTIME_KEY.to_string())
    }

    /// Run the declared retention now and then every hour, until this
    /// console is dropped. A candidate launch takes its census once and
    /// ends. A console that declares no retention spawns nothing, and the
    /// runs of one console log are spawned once, however often this is
    /// called. Called outside an async runtime it spawns nothing and says
    /// so; a later call from inside one spawns the runs.
    pub fn spawn_log_retention_runs(&self) {
        let Some(declared) = self.inner.log_retention.declared() else {
            return;
        };
        let Ok(runtime_handle) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                retention_ms = declared.retention.retention_ms(),
                "console log retention: no async runtime to run on here; nothing is removed \
                 from the console log until the runs are spawned from one"
            );
            return;
        };
        if self
            .inner
            .log_retention
            .runs_spawned
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        // The runs are the log's, so they live as long as the console that
        // owns the projection, not as long as a view of it.
        let console = Arc::downgrade(self.inner.projection_owner.as_ref().unwrap_or(&self.inner));
        runtime_handle.spawn(async move {
            loop {
                let Some(inner) = console.upgrade() else {
                    return;
                };
                let console = MetaConsoleAggregator {
                    inner,
                    member_scope: None,
                };
                if let Err(error) = console.run_log_retention(super::current_time_ms()).await {
                    tracing::warn!(error = %error, "console log retention run failed");
                }
                drop(console);
                if declared.mode == ConsoleLogRetentionMode::CensusOnly {
                    return;
                }
                tokio::time::sleep(RETENTION_RUN_INTERVAL).await;
            }
        });
    }
}
