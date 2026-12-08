//! Retention of the console log by age: the declarations.
//!
//! A host may declare how long its console log keeps the frames retention
//! removes ([`ConsoleLogRetention`]). This module holds what such a
//! declaration is made of and what a run answers. Nothing here removes a
//! frame yet: a console declares nothing and runs nothing, and no bundled
//! store removes frames by age.

use std::collections::BTreeMap;

use super::MetaConsoleAggregator;
use super::store::ConsoleLogResult;
use super::types::{ConsoleCursor, ConsoleFrame};

/// The frame kind of the record a retention run leaves in the log.
pub const CONSOLE_LOG_PRUNED_FRAME_KIND: &str = "console_log_pruned";

/// How long a console log keeps the frames retention removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleLogRetention {
    retention_ms: u64,
}

impl ConsoleLogRetention {
    /// The shortest retention a host may declare: one hour.
    pub const MIN_RETENTION_MS: u64 = 60 * 60 * 1_000;

    /// A retention of `retention_ms` milliseconds.
    pub fn from_millis(retention_ms: u64) -> Result<Self, ConsoleLogRetentionError> {
        Ok(Self { retention_ms })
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
    /// A candidate launch: its runs remove nothing and count what the
    /// authoritative launch will remove.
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
/// ([`ConsoleLogStore::remove_frames_older_than`](super::ConsoleLogStore::remove_frames_older_than)).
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
    /// The run's record in the log. None when the run removed nothing.
    pub marker: Option<ConsoleFrame>,
    /// A candidate launch's count of the frames the authoritative launch
    /// will remove. None on a launch that removes.
    pub would_remove: Option<u64>,
}

impl MetaConsoleAggregator {
    /// Declare the retention of this console's log. Nothing is declared
    /// yet.
    pub fn declare_log_retention(
        &self,
        retention: ConsoleLogRetention,
        mode: ConsoleLogRetentionMode,
    ) -> ConsoleLogResult<()> {
        let _ = (retention, mode);
        Ok(())
    }

    /// The retention this console's log was declared with, if any.
    #[must_use]
    pub fn log_retention(&self) -> Option<ConsoleLogRetention> {
        None
    }

    /// One retention run at `now_ms`. None when the log declares no
    /// retention.
    pub async fn run_log_retention(
        &self,
        now_ms: u64,
    ) -> ConsoleLogResult<Option<ConsoleLogRetentionRun>> {
        let _ = now_ms;
        Ok(None)
    }
}
