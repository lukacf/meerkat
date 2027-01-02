//! Incremental transcript digest accumulator.
//!
//! # Why this exists
//!
//! [`transcript_messages_digest`](super::transcript_messages_digest) is the
//! durable identity of a transcript: it appears in `session_heads.head_revision`,
//! in every transcript-history graph, in rewrite CAS tokens, and in every save
//! guard. Recomputing it is O(document), and a turn boundary recomputed it a
//! dozen or more times — so an ordinary one-word turn on a 90 MB session cost
//! minutes of canonical-JSON + SHA-256 work that had nothing to do with the
//! delta being saved.
//!
//! # What this does NOT change
//!
//! The digest VALUE for the current format. `digest_format = 3` adds canonical
//! opaque-JSON values; the incremental byte stream itself remains element-wise.
//! The
//! byte stream that `serde_json::to_vec(&canonicalize_messages_for_digest(m))`
//! produces is
//!
//! ```text
//! "[" + json(c(m0)) + "," + json(c(m1)) + ... + "]"
//! ```
//!
//! which is append-extendable, and `sha2::Sha256` is `Clone`. So a retained
//! hasher midstate over the identity byte stream plus the appended suffix
//! yields the EXACT format-3 digest of the grown transcript. Every value this
//! module serves is byte-identical to a full recompute; only the cost differs.
//!
//! # Invalidation
//!
//! Staleness is prevented structurally, not by discipline: the accumulator is
//! a private field of [`TranscriptMessages`], which owns the message buffer and
//! exposes no `DerefMut`. Every write to the buffer therefore goes through one
//! of this type's typed mutators, and each mutator either extends the
//! accumulator (appends) or invalidates it (everything else). A new
//! message-mutation seam cannot be added without calling one of them, so the
//! invalidation set cannot silently drift.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::agent::compact::AssistantRowsPressure;
use crate::session_store::{SessionMessageRowPrefixAccumulator, SessionStoreError};
use crate::types::Message;

/// Bounded ring of retained prefix midstates, keyed by covered message count.
///
/// Guards ask exactly one prefix question — "digest of the incoming transcript
/// truncated to the previously persisted length" — so a handful of recent save
/// boundaries answers every hit that matters; anything else falls back to a
/// full recompute.
const BOUNDARY_RING_CAPACITY: usize = 8;

#[derive(Debug, Clone)]
struct Midstate {
    hasher: Sha256,
    covered: usize,
}

impl Midstate {
    fn finalize(&self) -> String {
        let mut hasher = self.hasher.clone();
        hasher.update(b"]");
        let digest = hasher.finalize();
        let mut out = String::with_capacity(digest.len() * 2 + 7);
        out.push_str("sha256:");
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in digest {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    fn absorb(&mut self, message: &Message) -> Result<(), serde_json::Error> {
        if self.covered > 0 {
            self.hasher.update(b",");
        }
        let canonical = super::canonicalize_message_for_digest(message);
        let bytes = serde_json::to_vec(&canonical)?;
        crate::digest_observability::record_content_digest_bytes(bytes.len() as u64);
        self.hasher.update(bytes);
        self.covered += 1;
        Ok(())
    }
}

/// Exact, append-extendable state of a transcript digest: the SHA-256
/// midstate over the identity byte stream of the first [`Self::covered`]
/// messages. [`Self::digest`] equals
/// [`transcript_messages_digest`](super::transcript_messages_digest) of those
/// messages, and [`Self::extended`] folds appended messages in O(appended),
/// so a holder of the midstate at one boundary can prove a later committed
/// head digest from the appended rows alone, without the prefix. In-memory
/// only: the midstate is not serializable.
#[doc(hidden)]
#[derive(Clone)]
pub struct TranscriptDigestMidstate {
    stream: Midstate,
}

impl std::fmt::Debug for TranscriptDigestMidstate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TranscriptDigestMidstate")
            .field("covered", &self.stream.covered)
            .finish_non_exhaustive()
    }
}

impl TranscriptDigestMidstate {
    /// The midstate over exactly `messages`.
    pub fn of_messages(messages: &[Message]) -> Result<Self, serde_json::Error> {
        let mut stream = Midstate {
            hasher: Sha256::new(),
            covered: 0,
        };
        stream.hasher.update(b"[");
        crate::digest_observability::record_content_digest_computation();
        for message in messages {
            stream.absorb(message)?;
        }
        Ok(Self { stream })
    }

    /// The midstate after appending `appended` to the covered messages.
    pub fn extended(&self, appended: &[Message]) -> Result<Self, serde_json::Error> {
        let mut stream = self.stream.clone();
        for message in appended {
            stream.absorb(message)?;
        }
        Ok(Self { stream })
    }

    /// Number of messages the midstate covers.
    #[must_use]
    pub fn covered(&self) -> usize {
        self.stream.covered
    }

    /// The transcript digest of the covered messages.
    #[must_use]
    pub fn digest(&self) -> String {
        self.stream.finalize()
    }
}

#[derive(Debug, Clone, Default)]
struct AccumulatorState {
    /// Midstate over the identity byte stream of the CURRENT message vector.
    /// `None` means "not seeded yet" (lazy) or "invalidated by a non-append
    /// mutation"; both degrade to a full recompute on the next query.
    stream_a: Option<Midstate>,
    /// Retained prefix midstates at previously witnessed boundaries.
    boundaries: VecDeque<Midstate>,
    /// Flat serialization of a prefix of these typed messages. Never a
    /// witness for stored bytes or for lineage through a splice.
    flat_rows: FlatRows,
    /// Exact audited-graph endpoint retained across ordinary appends and
    /// store-boundary acknowledgements.
    exact_row_anchor: Option<SessionMessageRowPrefixAccumulator>,
    /// Latest exact store-owned boundary installed by a verified
    /// head-canonical materialization or acknowledged commit.
    exact_row_committed: Option<SessionMessageRowPrefixAccumulator>,
    /// The installed lineage extended through every append performed on this
    /// buffer. Non-append mutations invalidate this live-current witness.
    exact_row_current: Option<SessionMessageRowPrefixAccumulator>,
    /// Store-verified WholeBlob bytes establish exact serialized-row lineage,
    /// but deriving its prefix eagerly would add another O(document) pass to
    /// every resume. The count advances across appends and materializes the
    /// prefix only if a rewrite or HeadCanonical conversion actually asks.
    lazy_exact_row_current_count: Option<u64>,
    /// Rows below this count whose operator-instruction entry rows were
    /// verified against their typed identities in this buffer
    /// (`Session::verify_operator_instruction_rows`), so a model request
    /// does not re-render and re-hash them. Appends keep it: they change no
    /// earlier row. Every other mutation drops it, as it drops the digest
    /// witnesses; an in-place scan keeps the rows below the lowest index it
    /// changed.
    verified_entry_rows: usize,
    /// Monotonic count of non-append transcript mutations. Observability for
    /// tests and diagnostics; correctness does not depend on it.
    epoch: u64,
    /// What an in-place scan whose mutation verdict is not yet known set
    /// aside when it began. Never served as a witness while parked.
    parked: Option<Box<ParkedScan>>,
    /// What the pressure estimates of this buffer's assistant rows add up
    /// to ([`KeptAssistantRowsPressure`]).
    assistant_rows: KeptAssistantRowsPressure,
}

/// A projection read must not expose a new digest in debug output.
#[derive(Clone, Default)]
struct FlatRows(Option<SessionMessageRowPrefixAccumulator>);

impl std::fmt::Debug for FlatRows {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FlatRows(..)")
    }
}

/// The sums a pressure estimate takes of the assistant rows among the
/// buffer's first `covered` rows, kept so that an estimate serializes each
/// assistant row once in the life of the buffer and not at every model call.
///
/// A read extends it over the rows the buffer was given since
/// ([`TranscriptDigestAccumulator::assistant_rows_pressure`]). An append
/// changes no covered row and leaves it. Every other seam that changes a row
/// ends it or keeps it by the rows it covers: a replacement and an in-place
/// rewrite of unknown shape drop it; an in-place scan sets it aside with the
/// witnesses, and brings it back when the scan changed nothing or changed
/// no row it covers; a removal is a scan from the removed row on. While a
/// scan has not reported, and after a scan that never will, the buffer
/// vouches for no sum and an estimate measures every row. A clone copies it
/// by value with the rows it is of.
///
/// It is a fact about one buffer in the memory of one process: never
/// stored, never sent, and part of no digest.
///
/// Nor is it printed: see the `Debug` impl below.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct KeptAssistantRowsPressure {
    /// The buffer's rows below this index are measured.
    covered: usize,
    pressure: AssistantRowsPressure,
}

/// The kept sums print no number. Two buffers that hold equal rows print
/// the same text whether or not an estimate has read one of them, and with
/// them whatever holds a buffer, up to a session.
impl std::fmt::Debug for KeptAssistantRowsPressure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("KeptAssistantRowsPressure(..)")
    }
}

impl KeptAssistantRowsPressure {
    /// What stays of it after an in-place change from row `lowest` on: all
    /// of it when it covers no changed row, and nothing otherwise, since it
    /// holds sums and not what each row added to them.
    fn kept_below(self, lowest: usize) -> Self {
        if self.covered <= lowest {
            self
        } else {
            Self::default()
        }
    }
}

/// The witnesses an in-place scan set aside when it began, until the scan
/// reports what it changed.
#[derive(Debug, Clone)]
struct ParkedScan {
    /// The witnesses of the rows the buffer held when the scan began.
    witnesses: AccumulatorState,
    /// The lowest row the scan may change. A scan that never reports (its
    /// future was dropped) is resolved as one that changed this row.
    lowest_row: usize,
}

/// Which rows a transcript buffer holds, as a number unique in this process.
///
/// A buffer draws one when it is made and again at every seam that changes a
/// row, so two buffers answer the same stamp only while one is a clone of
/// the other and neither has changed a row since. Whoever kept a result
/// computed from a buffer's rows asks the buffer for its stamp to learn
/// whether its rows are still those rows, without comparing them.
///
/// Neither of the buffer's other answers serves for that. The mutation epoch
/// counts the non-append mutations of one buffer, so two clones that each
/// append a different row hold different rows under the same epoch. The
/// transcript's revision is the digest of the rows, which is the durable
/// identity this module exists to avoid recomputing: asking for it costs a
/// pass over the rows whenever no witness covers them.
///
/// A stamp is a fact about one buffer in the memory of one process. It is
/// never stored and never sent, and nothing compares it across processes: a
/// buffer read back from a store draws a new one, and two buffers that hold
/// equal rows without being clones answer different stamps.
///
/// Nor is its number printed: see the `Debug` impl below.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct TranscriptRowsStamp(u64);

impl TranscriptRowsStamp {
    /// A stamp no buffer of this process has answered before.
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A stamp prints no number. Two buffers that hold equal rows without being
/// clones (two sessions decoded from the same stored bytes, for one) answer
/// different stamps, and whatever holds a stamp, up to a session, prints the
/// same text for both.
impl std::fmt::Debug for TranscriptRowsStamp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TranscriptRowsStamp(..)")
    }
}

/// Retained SHA-256 midstate over the transcript identity byte stream.
#[derive(Debug)]
pub(crate) struct TranscriptDigestAccumulator {
    /// Boxed deliberately: `Session` is embedded in the agent's async state
    /// machine, whose futures compose sizes additively through nesting, so
    /// every inline byte here is paid again at each spawn depth. Holding the
    /// state behind a pointer keeps `Session` small enough for the production
    /// spawn stack budget (pinned by rkat's
    /// `tools_full_with_explicit_auth_binding_can_spawn_within_production_stack_budget`,
    /// which this struct overflowed at 208 inline bytes — `stream_a`'s
    /// `Option<Midstate>` is 128 of them). One small allocation per session,
    /// against a struct that already heap-allocates its transcript, metadata
    /// map and Arc.
    state: Mutex<Box<AccumulatorState>>,
    /// The stamp of the rows this accumulator stands beside. It lives
    /// here, behind the buffer's pointer to its accumulator, so that
    /// `Session` does not grow inline.
    rows_stamp: TranscriptRowsStamp,
    /// The stamp the buffer answered when an in-place scan began whose
    /// verdict is not known yet. A scan that reports no change puts it back.
    stamp_before_scan: Option<TranscriptRowsStamp>,
}

impl Default for TranscriptDigestAccumulator {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            rows_stamp: TranscriptRowsStamp::next(),
            stamp_before_scan: None,
        }
    }
}

impl Clone for TranscriptDigestAccumulator {
    fn clone(&self) -> Self {
        Self {
            state: Mutex::new(self.locked().clone()),
            // A clone holds the rows its source holds.
            rows_stamp: self.rows_stamp,
            stamp_before_scan: self.stamp_before_scan,
        }
    }
}

thread_local! {
    /// Focused meerkat-core unit tests cross-check every witness-served digest
    /// against a full recompute, so a missed invalidation seam fails loudly
    /// without turning every downstream debug/integration build back into an
    /// O(document) runtime.
    ///
    /// The cross-check deliberately uses the UNCOUNTED digest helper: it is
    /// verification scaffolding, so it must not appear in the
    /// `session_content_digest_computations` budget the regression tests
    /// measure.
    static CROSS_CHECK_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

pub(crate) fn take_verification_sample() -> bool {
    if cfg!(test) {
        CROSS_CHECK_ENABLED.with(std::cell::Cell::get)
    } else {
        // Production hot paths must remain O(delta) from the first turn after
        // every restart. Correctness comes from byte-bound structural
        // witnesses and mutation-exhaustive invalidation; full recomputation
        // belongs to explicit verification/migration phases, not a hidden
        // process-start sampling cliff.
        false
    }
}

impl TranscriptDigestAccumulator {
    fn locked(&self) -> std::sync::MutexGuard<'_, Box<AccumulatorState>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Non-append mutation count. Diagnostics/tests only.
    pub(crate) fn epoch(&self) -> u64 {
        self.locked().epoch
    }

    /// The rows changed, or may have: answer a stamp nothing has read.
    fn advance_rows_stamp(&mut self) {
        self.rows_stamp = TranscriptRowsStamp::next();
        self.stamp_before_scan = None;
    }

    /// Drop every retained midstate and advance the mutation epoch.
    fn invalidate(&mut self) {
        self.advance_rows_stamp();
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.stream_a = None;
        state.boundaries.clear();
        state.flat_rows = FlatRows::default();
        state.exact_row_anchor = None;
        state.exact_row_committed = None;
        state.exact_row_current = None;
        state.lazy_exact_row_current_count = None;
        state.verified_entry_rows = 0;
        state.parked = None;
        state.assistant_rows = KeptAssistantRowsPressure::default();
        state.epoch = state.epoch.saturating_add(1);
    }

    /// The sums a pressure estimate takes of the assistant rows of
    /// `messages`, the buffer's rows, with their shape; `None` when the
    /// buffer cannot vouch for them.
    ///
    /// The assistant rows the buffer was given since the last read are
    /// serialized here, once, and added to what is kept. A row that cannot
    /// be serialized ends the read: what was measured before it stays, the
    /// answer is `None`, and the estimate that asked measures every row
    /// itself and meets the row's error there. The answer is also `None`
    /// while an in-place scan has not reported what it changed.
    fn assistant_rows_pressure(&self, messages: &[Message]) -> Option<AssistantRowsPressure> {
        let mut state = self.locked();
        if state.parked.is_some() {
            return None;
        }
        let mut kept = state.assistant_rows;
        if kept.covered > messages.len() {
            kept = KeptAssistantRowsPressure::default();
        }
        let mut serialized = 0;
        let mut measured = true;
        for row in &messages[kept.covered..] {
            if kept.pressure.absorb(row).is_err() {
                measured = false;
                break;
            }
            kept.covered += 1;
            serialized += usize::from(matches!(row, Message::BlockAssistant(_)));
        }
        crate::digest_observability::record_transcript_pass(
            crate::digest_observability::TranscriptPass::AssistantRowSerialization,
            serialized,
        );
        state.assistant_rows = kept;
        measured.then_some(kept.pressure)
    }

    /// Fold appended messages into the retained midstate.
    ///
    /// A not-yet-seeded accumulator stays unseeded (seeding needs the whole
    /// vector and is deferred to the first digest query). Retained prefix
    /// boundaries survive an append by construction.
    fn extend(&mut self, appended: &[Message]) {
        self.advance_rows_stamp();
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.lazy_exact_row_current_count =
            state
                .lazy_exact_row_current_count
                .and_then(|current_count| {
                    u64::try_from(appended.len())
                        .ok()
                        .and_then(|appended_count| current_count.checked_add(appended_count))
                });
        if let Some(current) = state.exact_row_current.take() {
            let serialized = appended
                .iter()
                .map(serde_json::to_vec)
                .collect::<Result<Vec<_>, _>>();
            state.exact_row_current = serialized
                .ok()
                .and_then(|rows| current.extend_serialized_rows(&rows).ok());
        }
        if let Some(stream) = state.stream_a.as_mut() {
            for message in appended {
                if stream.absorb(message).is_err() {
                    // A message that cannot serialize also cannot be digested
                    // by the full path; drop every retained state and let the
                    // recompute surface the typed error at the call site.
                    state.stream_a = None;
                    state.boundaries.clear();
                    state.epoch = state.epoch.saturating_add(1);
                    return;
                }
            }
        }
    }

    /// Park the accumulator across an in-place scan of unknown outcome that
    /// changes no row below `lowest_row`.
    ///
    /// The scan may change a row at any point, so the buffer answers a new
    /// stamp from here on. The one it answered is kept for a scan that
    /// reports no change; a scan that never reports (its future was
    /// dropped) leaves the new one, and the next scan keeps that.
    ///
    /// What an earlier scan parked and never reported on does not outlive
    /// this call: the buffer resolves such a scan before it begins the next
    /// one ([`Self::unreported_scan_lowest_row`]), and whatever is still
    /// parked here is dropped, so that no report can bring it back.
    fn begin_in_place_scan(&mut self, lowest_row: usize) {
        self.stamp_before_scan = Some(self.rows_stamp);
        self.rows_stamp = TranscriptRowsStamp::next();
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.parked = None;
        if state.stream_a.is_none()
            && state.boundaries.is_empty()
            && state.flat_rows.0.is_none()
            && state.exact_row_anchor.is_none()
            && state.exact_row_committed.is_none()
            && state.exact_row_current.is_none()
            && state.lazy_exact_row_current_count.is_none()
            && state.verified_entry_rows == 0
            && state.assistant_rows == KeptAssistantRowsPressure::default()
        {
            return;
        }
        let witnesses = AccumulatorState {
            stream_a: state.stream_a.take(),
            boundaries: std::mem::take(&mut state.boundaries),
            flat_rows: std::mem::take(&mut state.flat_rows),
            exact_row_anchor: state.exact_row_anchor.take(),
            exact_row_committed: state.exact_row_committed.take(),
            exact_row_current: state.exact_row_current.take(),
            lazy_exact_row_current_count: state.lazy_exact_row_current_count.take(),
            verified_entry_rows: std::mem::take(&mut state.verified_entry_rows),
            epoch: state.epoch,
            parked: None,
            assistant_rows: std::mem::take(&mut state.assistant_rows),
        };
        state.parked = Some(Box::new(ParkedScan {
            witnesses,
            lowest_row,
        }));
    }

    /// The lowest row a scan that began and never reported may have changed.
    ///
    /// A scan is still parked when another begins only if its future was
    /// dropped between its begin and its report. The buffer resolves it
    /// from this row on, as that scan's own error return would have, before
    /// it parks anything for the next scan.
    fn unreported_scan_lowest_row(&mut self) -> Option<usize> {
        self.state
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .parked
            .as_ref()
            .map(|parked| parked.lowest_row)
    }

    /// Resolve a parked in-place scan.
    ///
    /// `None` (the scan changed nothing) restores the parked state. A mutation
    /// invalidates every content/current-row witness and bumps the epoch, but
    /// may retain an exact durable-row ANCHOR when the lowest changed index is
    /// at or beyond the anchor's row count: by construction no row committed
    /// by that prefix changed. Dropping the scope without calling this — an
    /// early `?` return — leaves the accumulator invalidated, which is the
    /// fail-safe direction.
    ///
    /// The verified entry rows below the lowest changed index stay verified,
    /// for the same reason.
    ///
    /// Returns whether a mutation dropped a lineage that was only the lazy
    /// WholeBlob mark (no installed prefix); the caller re-marks it at the
    /// post-scan length.
    fn finish_in_place_scan(&mut self, lowest_mutated_index: Option<usize>) -> bool {
        // A scan that changed nothing leaves the rows the buffer held when
        // it began, so the buffer answers the stamp it answered then.
        let stamp_before_scan = self.stamp_before_scan.take();
        if lowest_mutated_index.is_none()
            && let Some(stamp) = stamp_before_scan
        {
            self.rows_stamp = stamp;
        }
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        let Some(parked) = state.parked.take() else {
            if lowest_mutated_index.is_some() {
                state.stream_a = None;
                state.boundaries.clear();
                state.flat_rows = FlatRows::default();
                state.exact_row_anchor = None;
                state.exact_row_committed = None;
                state.exact_row_current = None;
                state.lazy_exact_row_current_count = None;
                state.verified_entry_rows = 0;
                state.assistant_rows = KeptAssistantRowsPressure::default();
                state.epoch = state.epoch.saturating_add(1);
            }
            return false;
        };
        let parked = parked.witnesses;
        if let Some(lowest_mutated_index) = lowest_mutated_index {
            let lazy_whole_blob_lineage = parked.lazy_exact_row_current_count.is_some()
                && parked.exact_row_anchor.is_none()
                && parked.exact_row_committed.is_none()
                && parked.exact_row_current.is_none();
            // A scan that reports held the buffer from its begin on, so
            // the buffer was given nothing meanwhile. A scan resolved when
            // the next one begins (its future was dropped) can meet a
            // boundary the buffer was given since, as an acknowledged
            // commit installs one. That boundary is of the rows as they
            // stand: it stays, with its anchor, and what the scan set aside
            // fills only a buffer that was given none.
            if state.exact_row_committed.is_none() {
                state.exact_row_anchor = parked.exact_row_anchor.filter(|anchor| {
                    u64::try_from(lowest_mutated_index)
                        .is_ok_and(|index| index >= anchor.row_count())
                });
                state.exact_row_committed = parked.exact_row_committed.filter(|committed| {
                    u64::try_from(lowest_mutated_index)
                        .is_ok_and(|index| index >= committed.row_count())
                });
            }
            state.verified_entry_rows = parked.verified_entry_rows.min(lowest_mutated_index);
            // The sums of the assistant rows below the lowest changed row
            // are still of those rows. The buffer held none of its own
            // while the scan was parked.
            state.assistant_rows = parked.assistant_rows.kept_below(lowest_mutated_index);
            state.epoch = state.epoch.saturating_add(1);
            return lazy_whole_blob_lineage;
        }
        state.stream_a = parked.stream_a;
        state.boundaries = parked.boundaries;
        state.flat_rows = parked.flat_rows;
        state.exact_row_anchor = parked.exact_row_anchor;
        state.exact_row_committed = parked.exact_row_committed;
        state.exact_row_current = parked.exact_row_current;
        state.lazy_exact_row_current_count = parked.lazy_exact_row_current_count;
        state.verified_entry_rows = parked.verified_entry_rows;
        state.assistant_rows = parked.assistant_rows;
        false
    }

    /// Re-derive the live-current lineage after a known-index mutation kept an
    /// exact prefix. Only rows after the nearest retained prefix are encoded.
    fn rebuild_exact_row_current_from_retained_prefix(&mut self, messages: &[Message]) {
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        let Some(base) = [
            state.exact_row_anchor.as_ref(),
            state.exact_row_committed.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter(|prefix| prefix.row_count() <= messages.len() as u64)
        .max_by_key(|prefix| prefix.row_count())
        .cloned() else {
            return;
        };
        let Ok(start) = usize::try_from(base.row_count()) else {
            return;
        };
        let serialized = messages[start..]
            .iter()
            .map(serde_json::to_vec)
            .collect::<Result<Vec<_>, _>>();
        state.exact_row_current = serialized
            .ok()
            .and_then(|rows| base.extend_serialized_rows(&rows).ok());
    }

    fn install_exact_row_prefix(&self, prefix: SessionMessageRowPrefixAccumulator) {
        let mut state = self.locked();
        state.lazy_exact_row_current_count = None;
        if state.exact_row_anchor.is_none() {
            state.exact_row_anchor = Some(prefix.clone());
        }
        state.exact_row_committed = Some(prefix.clone());
        state.exact_row_current = Some(prefix);
    }

    fn install_exact_row_lineage(
        &self,
        anchor: SessionMessageRowPrefixAccumulator,
        current: SessionMessageRowPrefixAccumulator,
    ) {
        let mut state = self.locked();
        state.lazy_exact_row_current_count = None;
        state.exact_row_anchor = Some(anchor);
        // Graph replay can install a new semantic endpoint before its rewrite
        // is physically committed. Preserve an already witnessed store
        // boundary across that preflight; cold materialization has no prior
        // boundary and therefore adopts the verified current prefix.
        if state.exact_row_committed.is_none() {
            state.exact_row_committed = Some(current.clone());
        }
        state.exact_row_current = Some(current);
    }

    fn committed_row_prefix_count(&self) -> Option<u64> {
        self.locked()
            .exact_row_committed
            .as_ref()
            .map(SessionMessageRowPrefixAccumulator::row_count)
    }

    fn verified_entry_rows(&self) -> usize {
        self.locked().verified_entry_rows
    }

    fn record_verified_entry_rows(&self, count: usize) {
        let mut state = self.locked();
        // A parked scan may be changing rows; nothing is recorded under it.
        if state.parked.is_none() {
            state.verified_entry_rows = state.verified_entry_rows.max(count);
        }
    }

    fn exact_row_prefix_at(&self, row_count: u64) -> Option<SessionMessageRowPrefixAccumulator> {
        let state = self.locked();
        state
            .exact_row_current
            .as_ref()
            .filter(|prefix| prefix.row_count() == row_count)
            .or_else(|| {
                state
                    .exact_row_committed
                    .as_ref()
                    .filter(|prefix| prefix.row_count() == row_count)
            })
            .or_else(|| {
                state
                    .exact_row_anchor
                    .as_ref()
                    .filter(|prefix| prefix.row_count() == row_count)
            })
            .cloned()
    }

    fn mark_lazy_exact_row_current(&self, row_count: u64) {
        let mut state = self.locked();
        if state.exact_row_current.is_none() {
            state.lazy_exact_row_current_count = Some(row_count);
        }
    }

    fn lazy_exact_row_current_matches(&self, row_count: u64) -> bool {
        self.locked().lazy_exact_row_current_count == Some(row_count)
    }

    fn exact_row_lineage_extends(
        &self,
        anchor: &SessionMessageRowPrefixAccumulator,
        current_count: u64,
    ) -> bool {
        let state = self.locked();
        (state.exact_row_anchor.as_ref() == Some(anchor)
            || state.exact_row_committed.as_ref() == Some(anchor))
            && state
                .exact_row_current
                .as_ref()
                .is_some_and(|current| current.row_count() == current_count)
    }

    /// Digest of `messages` — witness-served when the retained midstate covers
    /// exactly this vector, a full seeding pass otherwise.
    ///
    /// Either way the current count is recorded as a boundary: taking the full
    /// digest of a transcript is exactly the act that makes that length a save
    /// boundary, and the next turn's guard asks for the digest of that prefix.
    fn digest(&self, messages: &[Message]) -> Result<String, serde_json::Error> {
        if let Some(witness) = self.witness(messages) {
            let mut state = self.locked();
            if let Some(stream) = state.stream_a.clone() {
                record_boundary(&mut state, &stream);
            }
            return Ok(witness);
        }
        let mut state = self.locked();
        let mut stream = Midstate {
            hasher: Sha256::new(),
            covered: 0,
        };
        stream.hasher.update(b"[");
        crate::digest_observability::record_content_digest_computation();
        for message in messages {
            stream.absorb(message)?;
        }
        let digest = stream.finalize();
        record_boundary(&mut state, &stream);
        state.stream_a = Some(stream);
        Ok(digest)
    }

    /// Digest of `messages` when a retained midstate already covers it.
    fn witness(&self, messages: &[Message]) -> Option<String> {
        let state = self.locked();
        let stream = state.stream_a.as_ref()?;
        if stream.covered != messages.len() {
            return None;
        }
        let digest = stream.finalize();
        drop(state);
        if take_verification_sample()
            && let Ok(recomputed) = super::transcript_messages_digest_uncounted(messages)
        {
            assert_eq!(
                digest, recomputed,
                "transcript digest accumulator served a stale witness: a message-mutation \
                 seam extended or replaced the transcript without invalidating the midstate"
            );
        }
        Some(digest)
    }

    /// Digest of the first `count` messages when a retained boundary covers
    /// exactly that prefix.
    fn prefix_witness(&self, messages: &[Message], count: usize) -> Option<String> {
        if count > messages.len() {
            return None;
        }
        let state = self.locked();
        let boundary = state
            .boundaries
            .iter()
            .find(|midstate| midstate.covered == count)
            .or_else(|| {
                state
                    .stream_a
                    .as_ref()
                    .filter(|stream| stream.covered == count)
            })?;
        let digest = boundary.finalize();
        drop(state);
        if take_verification_sample()
            && let Ok(recomputed) = super::transcript_messages_digest_uncounted(&messages[..count])
        {
            assert_eq!(
                digest, recomputed,
                "transcript digest accumulator served a stale prefix witness: a \
                 message-mutation seam rewrote a retained prefix without invalidating the ring"
            );
        }
        Some(digest)
    }
}

fn record_boundary(state: &mut AccumulatorState, stream: &Midstate) {
    if state
        .boundaries
        .iter()
        .any(|midstate| midstate.covered == stream.covered)
    {
        return;
    }
    if state.boundaries.len() >= BOUNDARY_RING_CAPACITY {
        state.boundaries.pop_front();
    }
    state.boundaries.push_back(stream.clone());
}

/// The live transcript buffer plus its incremental digest accumulator.
///
/// Reads deref to the message vector. Writes have no `DerefMut`: they must go
/// through the typed mutators below, each of which states its effect on the
/// accumulator. That is the whole invalidation-exhaustiveness argument.
#[derive(Debug)]
pub(crate) struct TranscriptMessages {
    messages: Arc<Vec<Message>>,
    /// Boxed for the same reason the state inside it is: `Session` rides the
    /// agent's nested async futures against a 2 MB production stack budget.
    accumulator: Box<TranscriptDigestAccumulator>,
}

impl Default for TranscriptMessages {
    fn default() -> Self {
        let accumulator = TranscriptDigestAccumulator::default();
        let empty = SessionMessageRowPrefixAccumulator::empty();
        accumulator.install_exact_row_lineage(empty.clone(), empty);
        Self {
            messages: Arc::default(),
            accumulator: Box::new(accumulator),
        }
    }
}

impl Clone for TranscriptMessages {
    fn clone(&self) -> Self {
        Self {
            messages: Arc::clone(&self.messages),
            accumulator: Box::new((*self.accumulator).clone()),
        }
    }
}

impl std::ops::Deref for TranscriptMessages {
    type Target = Vec<Message>;

    fn deref(&self) -> &Self::Target {
        &self.messages
    }
}

impl TranscriptMessages {
    /// Shared handle for the copy-on-write buffer. Reads only: mutating
    /// through a cloned `Arc` would bypass the accumulator.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn arc(&self) -> &Arc<Vec<Message>> {
        &self.messages
    }

    /// Adopt an owned message vector. The accumulator starts unseeded; the
    /// first digest query pays one full pass.
    pub(crate) fn from_vec(messages: Vec<Message>) -> Self {
        Self {
            messages: Arc::new(messages),
            accumulator: Box::default(),
        }
    }

    /// Adopt a fresh branch transcript whose current rows establish a new
    /// lineage origin rather than continuing a durable store strand.
    pub(crate) fn from_fresh_branch(messages: Vec<Message>) -> Self {
        let transcript = Self::from_vec(messages);
        if let Ok(prefix) = SessionMessageRowPrefixAccumulator::from_messages(&transcript.messages)
        {
            transcript
                .accumulator
                .install_exact_row_lineage(prefix.clone(), prefix);
        }
        transcript
    }

    /// Install exact durable-row lineage proven by a head materialization or
    /// acknowledged prepared commit.
    pub(crate) fn install_exact_row_prefix(
        &self,
        prefix: SessionMessageRowPrefixAccumulator,
    ) -> bool {
        if prefix.row_count() != self.messages.len() as u64 {
            return false;
        }
        self.accumulator.install_exact_row_prefix(prefix);
        true
    }

    pub(crate) fn install_exact_row_lineage(
        &self,
        anchor: SessionMessageRowPrefixAccumulator,
        current: SessionMessageRowPrefixAccumulator,
    ) -> bool {
        if anchor.row_count() > current.row_count()
            || current.row_count() != self.messages.len() as u64
        {
            return false;
        }
        self.accumulator.install_exact_row_lineage(anchor, current);
        true
    }

    /// Row count of the exact durable-row boundary this buffer still
    /// witnesses, when one is live. Rows below this count are bound into a
    /// store-extendable prefix commitment; a non-append mutation inside it
    /// cannot be represented by an ordinary incremental append.
    pub(crate) fn committed_row_prefix_count(&self) -> Option<u64> {
        self.accumulator.committed_row_prefix_count()
    }

    /// Rows below this count hold operator-instruction entry rows this buffer
    /// already verified against their typed identities. A row below it cannot
    /// change without a non-append mutation, which lowers the count.
    pub(crate) fn verified_entry_row_count(&self) -> usize {
        self.accumulator
            .verified_entry_rows()
            .min(self.messages.len())
    }

    /// Record that every operator-instruction entry row below `count` holds
    /// the bytes its typed identity names.
    pub(crate) fn record_verified_entry_rows(&self, count: usize) {
        self.accumulator
            .record_verified_entry_rows(count.min(self.messages.len()));
    }

    /// The prefix obtained by serializing all current messages in order.
    /// Appends preserve the covered rows and the next projection extends
    /// them lazily. All other mutations invalidate or park the projection.
    /// Physical rows can have older encodings and operation lineage can
    /// include splices, so neither is a source for this flat projection.
    pub(crate) fn flat_row_prefix(
        &self,
    ) -> Result<SessionMessageRowPrefixAccumulator, SessionStoreError> {
        let previous = self.accumulator.locked().flat_rows.0.clone();
        let prefix = match previous {
            Some(prefix) if prefix.row_count() == self.messages.len() as u64 => return Ok(prefix),
            Some(prefix) if prefix.row_count() < self.messages.len() as u64 => {
                prefix.extend_messages(&self.messages[prefix.row_count() as usize..])?
            }
            _ => SessionMessageRowPrefixAccumulator::from_messages(&self.messages)?,
        };
        let mut state = self.accumulator.locked();
        if state.parked.is_none() {
            state.flat_rows.0 = Some(prefix.clone());
        }
        Ok(prefix)
    }

    /// Exact durable-row prefix witnessed at `row_count`, if it is either the
    /// last installed authority or that authority extended only by appends.
    pub(crate) fn exact_row_prefix_at(
        &self,
        row_count: u64,
    ) -> Option<SessionMessageRowPrefixAccumulator> {
        if let Some(prefix) = self.accumulator.exact_row_prefix_at(row_count) {
            return Some(prefix);
        }
        if u64::try_from(self.messages.len()).ok() != Some(row_count)
            || !self.accumulator.lazy_exact_row_current_matches(row_count)
        {
            return None;
        }
        let prefix = SessionMessageRowPrefixAccumulator::from_messages(&self.messages).ok()?;
        self.accumulator
            .install_exact_row_lineage(prefix.clone(), prefix.clone());
        Some(prefix)
    }

    /// Mark exact row lineage proven by store-owned WholeBlob bytes without
    /// reserializing the transcript during every load.
    pub(crate) fn mark_lazy_whole_blob_row_lineage(&self) {
        if let Ok(row_count) = u64::try_from(self.messages.len()) {
            self.accumulator.mark_lazy_exact_row_current(row_count);
        }
    }

    pub(crate) fn exact_row_lineage_extends(
        &self,
        anchor: &SessionMessageRowPrefixAccumulator,
        current_count: u64,
    ) -> bool {
        self.accumulator
            .exact_row_lineage_extends(anchor, current_count)
    }

    // A shared transcript must detach on append. Cloning a Vec via
    // Arc::make_mut fills it exactly, so the append immediately grows it.
    // Allocate the grown buffer first and clone the existing rows once.
    fn for_append(messages: &mut Arc<Vec<Message>>, additional: usize) -> &mut Vec<Message> {
        if !messages.is_empty() && Arc::strong_count(messages) > 1 {
            let len = messages.len();
            let mut detached = Vec::with_capacity(len + len.max(additional));
            detached.extend_from_slice(messages);
            *messages = Arc::new(detached);
        }
        Arc::make_mut(messages)
    }

    /// SEAM (append): fold one appended message into the accumulator.
    pub(crate) fn push(&mut self, message: Message) {
        let Self {
            messages,
            accumulator,
        } = self;
        let inner = Self::for_append(messages, 1);
        inner.push(message);
        let appended = &inner[inner.len() - 1..];
        accumulator.extend(appended);
    }

    /// SEAM (append): fold an appended batch into the accumulator.
    pub(crate) fn extend_batch(&mut self, appended: Vec<Message>) {
        if appended.is_empty() {
            return;
        }
        let Self {
            messages,
            accumulator,
        } = self;
        let inner = Self::for_append(messages, appended.len());
        let start = inner.len();
        inner.extend(appended);
        accumulator.extend(&inner[start..]);
    }

    /// SEAM (replacement): install a new transcript; invalidates.
    pub(crate) fn replace(&mut self, messages: Vec<Message>) {
        self.messages = Arc::new(messages);
        self.accumulator.invalidate();
    }

    /// SEAM (in-place rewrite of unknown shape): invalidates unconditionally.
    #[cfg(test)]
    pub(crate) fn mutate_in_place(&mut self) -> &mut Vec<Message> {
        self.accumulator.invalidate();
        Arc::make_mut(&mut self.messages)
    }

    /// SEAM (in-place media scan): parks the accumulator until the scan
    /// reports whether it mutated anything. Must be paired with
    /// [`Self::finish_in_place_scan`]; an unpaired call (early error return)
    /// leaves the accumulator invalidated.
    pub(crate) fn begin_in_place_scan(&mut self) -> &mut Vec<Message> {
        self.begin_in_place_scan_from(0)
    }

    /// [`Self::begin_in_place_scan`] for a scan that changes no row below
    /// `lowest_row`.
    ///
    /// A scan that began and never reported (its future was dropped between
    /// two rows) may have changed any row from its own lowest row on. It is
    /// resolved here, before this scan parks anything, as its error return
    /// would have resolved it: an exact durable-row boundary below its
    /// lowest row is kept, a lineage that was only the lazy WholeBlob mark
    /// is marked again, and every other witness of the rows before it is
    /// dropped. So no report of this scan or of a later one brings back a
    /// witness of rows the unreported scan may have changed.
    ///
    /// What the buffer was given since that scan began stands: a boundary
    /// installed in between, as an acknowledged commit installs one, is of
    /// the rows as they are, and the resolution leaves it and its anchor in
    /// place.
    pub(crate) fn begin_in_place_scan_from(&mut self, lowest_row: usize) -> &mut Vec<Message> {
        if let Some(unreported) = self.accumulator.unreported_scan_lowest_row() {
            self.finish_in_place_scan(Some(unreported));
        }
        self.accumulator.begin_in_place_scan(lowest_row);
        Arc::make_mut(&mut self.messages)
    }

    /// Resolve a parked in-place scan with the lowest mutated message index
    /// (`None` = the scan changed nothing, so the witness stays valid).
    ///
    /// A mutation keeps a lineage that was only the lazy WholeBlob mark: a
    /// WholeBlob document is re-serialized whole, scanned rows included, so
    /// the mark is set again at the post-scan length.
    pub(crate) fn finish_in_place_scan(&mut self, lowest_mutated_index: Option<usize>) {
        let lazy_whole_blob_lineage = self.accumulator.finish_in_place_scan(lowest_mutated_index);
        if lowest_mutated_index.is_some() {
            self.accumulator
                .rebuild_exact_row_current_from_retained_prefix(&self.messages);
        }
        if lazy_whole_blob_lineage {
            self.mark_lazy_whole_blob_row_lineage();
        }
    }

    /// SEAM (removal of one row): take out the row at `index`. It is an
    /// in-place change from `index` on, so every exact durable-row prefix
    /// and every verified entry row before it is kept, and every other
    /// witness is dropped. The caller keeps `index` beyond every committed
    /// row.
    pub(crate) fn remove_row(&mut self, index: usize) -> Option<Message> {
        if index >= self.messages.len() {
            return None;
        }
        let removed = self.begin_in_place_scan().remove(index);
        self.finish_in_place_scan(Some(index));
        Some(removed)
    }

    /// Format-2 transcript digest of the current buffer.
    pub(crate) fn digest(&self) -> Result<String, serde_json::Error> {
        self.accumulator.digest(&self.messages)
    }

    /// Format-2 transcript digest, only when a retained midstate already
    /// proves it (never seeds, never recomputes).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn digest_witness(&self) -> Option<String> {
        self.accumulator.witness(&self.messages)
    }

    /// Format-2 digest of the first `count` messages, only when a retained
    /// boundary already proves it.
    pub(crate) fn prefix_digest_witness(&self, count: usize) -> Option<String> {
        self.accumulator.prefix_witness(&self.messages, count)
    }

    /// Non-append mutation count of this buffer.
    pub(crate) fn mutation_epoch(&self) -> u64 {
        self.accumulator.epoch()
    }

    /// Which rows this buffer holds ([`TranscriptRowsStamp`]): the same as
    /// another buffer's only while one is a clone of the other and neither
    /// changed a row since.
    pub(crate) fn rows_stamp(&self) -> TranscriptRowsStamp {
        self.accumulator.rows_stamp
    }

    /// The sums a pressure estimate takes of this buffer's assistant rows,
    /// with their shape, when the buffer can vouch for them
    /// ([`KeptAssistantRowsPressure`]). The rows it was given since the last
    /// read are measured here, once.
    pub(crate) fn assistant_rows_pressure(&self) -> Option<AssistantRowsPressure> {
        self.accumulator.assistant_rows_pressure(&self.messages)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::types::{Message, UserMessage};

    fn user(text: &str) -> Message {
        Message::User(UserMessage::text(text))
    }

    fn transcript(count: usize) -> Vec<Message> {
        (0..count).map(|i| user(&format!("m{i}"))).collect()
    }

    #[test]
    fn flat_row_projection_tracks_only_the_unchanged_typed_prefix() {
        fn check(messages: &TranscriptMessages) {
            let rows = messages
                .iter()
                .map(serde_json::to_vec)
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let expected = SessionMessageRowPrefixAccumulator::from_serialized_rows(&rows).unwrap();
            assert_eq!(messages.flat_row_prefix().unwrap(), expected);
            assert_eq!(messages.flat_row_prefix().unwrap(), expected);
        }
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        check(&messages);
        let original = messages.clone();
        messages.push(user("append"));
        messages.extend_batch(transcript(3));
        assert_eq!(
            messages
                .accumulator
                .locked()
                .flat_rows
                .0
                .as_ref()
                .unwrap()
                .row_count(),
            3
        );
        check(&messages);
        check(&original);
        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(None);
        assert!(messages.accumulator.locked().flat_rows.0.is_some());
        messages.begin_in_place_scan()[1] = user("mutated");
        messages.finish_in_place_scan(Some(1));
        assert!(messages.accumulator.locked().flat_rows.0.is_none());
        check(&messages);
        messages.begin_in_place_scan_from(2)[2] = user("abandoned");
        check(&messages);
        assert!(messages.accumulator.locked().flat_rows.0.is_none());
        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(None);
        check(&messages);
        assert!(messages.remove_row(0).is_some());
        check(&messages);
        messages.mutate_in_place().reverse();
        check(&messages);
        messages.replace(transcript(5));
        check(&messages);
    }

    #[test]
    fn flat_row_projection_never_borrows_or_replaces_durable_authority() {
        use crate::session_store::{SessionHead, TranscriptStrandId};
        let mut session = crate::Session::new();
        session.push(user("text"));
        let row = serde_json::to_vec(&session.messages()[0]).unwrap();
        let flat =
            SessionMessageRowPrefixAccumulator::from_serialized_rows(std::slice::from_ref(&row))
                .unwrap();
        let mut older = row;
        older.push(b' ');
        let stored = SessionMessageRowPrefixAccumulator::from_serialized_rows(&[older]).unwrap();
        assert_ne!(flat, stored);
        assert!(
            session
                .messages
                .install_exact_row_lineage(stored.clone(), stored.clone())
        );
        let typed = SessionHead::from_session(&session, TranscriptStrandId::root(), 0).unwrap();
        assert_eq!(typed.message_row_prefix.as_ref(), Some(&flat));
        let restored = SessionHead::from_session_with_proved_inline_storage_authority(
            &session,
            TranscriptStrandId::root(),
            Default::default(),
            stored.clone(),
        )
        .unwrap();
        let anchor = restored.row_lineage_anchor.as_ref().unwrap();
        assert_eq!(anchor.materialized_prefix(), &flat);
        assert_eq!(anchor.prefix(), &stored);
        assert_eq!(session.messages.exact_row_prefix_at(1), Some(stored));
    }

    /// The accumulator folds per-message canonical bytes; that is only the
    /// same byte stream the whole-vector digest hashes because transcript
    /// canonicalization is element-wise. This pin fails the moment someone
    /// adds a cross-message normalization to
    /// `canonicalize_messages_for_digest`.
    #[test]
    fn canonicalize_messages_for_digest_is_element_wise() {
        let messages = transcript(6);
        let whole = super::super::canonicalize_messages_for_digest(&messages);
        let per_message = messages
            .iter()
            .map(super::super::canonicalize_message_for_digest)
            .collect::<Vec<_>>();
        assert_eq!(whole, per_message);

        // ... and the array's serialized bytes really are the delimiter-joined
        // element bytes, which is the accumulator's stream construction.
        let array_bytes = serde_json::to_vec(&whole).unwrap();
        let mut streamed = Vec::from(b"[".as_slice());
        for (index, message) in per_message.iter().enumerate() {
            if index > 0 {
                streamed.extend_from_slice(b",");
            }
            streamed.extend_from_slice(&serde_json::to_vec(message).unwrap());
        }
        streamed.extend_from_slice(b"]");
        assert_eq!(array_bytes, streamed);
    }

    /// Randomized over row sequences of mixed kinds and split points: the
    /// midstate at any prefix extended over the rest equals a full recompute
    /// of the whole transcript, and after a rewrite of a prefix row the same
    /// extension never matches the rewritten transcript's digest.
    #[test]
    fn public_midstate_extension_equals_full_recompute_and_a_rewrite_mismatches() {
        use crate::types::{AssistantBlock, BlockAssistantMessage, StopReason, UserMessage};
        // Deterministic LCG: reproducible sequences without a rand dependency.
        let mut state: u64 = 0x5eed_1234_abcd_0001;
        let mut next = move |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % bound
        };
        for round in 0..64 {
            let length = 1 + next(24) as usize;
            let messages: Vec<Message> = (0..length)
                .map(|index| {
                    let text = format!("round {round} row {index} value {}", next(1_000_000));
                    match next(3) {
                        0 => Message::User(UserMessage::text(text)),
                        1 => Message::BlockAssistant(BlockAssistantMessage::new(
                            vec![AssistantBlock::Text { text, meta: None }],
                            StopReason::EndTurn,
                        )),
                        _ => Message::System(crate::types::SystemMessage::new(text)),
                    }
                })
                .collect();
            let split = next(length as u64 + 1) as usize;
            let prefix = TranscriptDigestMidstate::of_messages(&messages[..split]).unwrap();
            let extended = prefix.extended(&messages[split..]).unwrap();
            let full = super::super::transcript_messages_digest(&messages).unwrap();
            assert_eq!(extended.covered(), length);
            assert_eq!(extended.digest(), full, "round {round} split {split}");
            if split > 0 {
                let target = next(split as u64) as usize;
                let mut rewritten = messages.clone();
                rewritten[target] =
                    Message::User(UserMessage::text(format!("rewritten row {target}")));
                let rewritten_full = super::super::transcript_messages_digest(&rewritten).unwrap();
                assert_ne!(
                    extended.digest(),
                    rewritten_full,
                    "round {round}: a rewrite of prefix row {target} must not match"
                );
                assert_ne!(
                    prefix.digest(),
                    super::super::transcript_messages_digest(&rewritten[..split]).unwrap()
                );
            }
        }
    }

    #[test]
    fn public_midstate_extends_to_the_full_digest() {
        let messages: Vec<Message> = (0..5)
            .map(|index| Message::User(crate::types::UserMessage::text(format!("row {index}"))))
            .collect();
        let full = super::super::transcript_messages_digest(&messages).unwrap();
        let prefix = TranscriptDigestMidstate::of_messages(&messages[..2]).unwrap();
        assert_eq!(prefix.covered(), 2);
        assert_eq!(
            prefix.digest(),
            super::super::transcript_messages_digest(&messages[..2]).unwrap()
        );
        let grown = prefix.extended(&messages[2..]).unwrap();
        assert_eq!(grown.covered(), 5);
        assert_eq!(grown.digest(), full);
        assert_eq!(
            TranscriptDigestMidstate::of_messages(&[]).unwrap().digest(),
            super::super::transcript_messages_digest(&[]).unwrap()
        );
        // A different appended row is a different digest.
        let other = prefix
            .extended(&[Message::User(crate::types::UserMessage::text("other"))])
            .unwrap();
        assert_ne!(
            other.digest(),
            super::super::transcript_messages_digest(&messages[..3]).unwrap()
        );
    }

    #[test]
    fn seeded_digest_matches_full_recompute() {
        for count in [0usize, 1, 2, 7, 40] {
            let messages = TranscriptMessages::from_vec(transcript(count));
            assert_eq!(
                messages.digest().unwrap(),
                super::super::transcript_messages_digest(&messages).unwrap(),
                "count {count}"
            );
        }
    }

    #[test]
    fn appended_digest_matches_full_recompute() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        // Seed.
        let _ = messages.digest().unwrap();
        messages.push(user("appended"));
        assert!(messages.digest_witness().is_some());
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
        messages.extend_batch(vec![user("a"), user("b")]);
        assert!(messages.digest_witness().is_some());
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    #[test]
    fn shared_append_preallocates_and_keeps_the_snapshot_digest() {
        let source = TranscriptMessages::from_vec(transcript(8));
        let original = source.digest().unwrap();
        let stamp = source.rows_stamp();
        for count in [1, 17] {
            let mut shared = Arc::clone(source.arc());
            let detached = TranscriptMessages::for_append(&mut shared, count);
            assert!(detached.capacity() >= detached.len() + count);

            let mut branch = source.clone();
            if count == 1 {
                branch.push(user("new"));
            } else {
                branch.extend_batch(transcript(count));
            }
            assert!(!Arc::ptr_eq(source.arc(), branch.arc()));
            assert_eq!(branch.len(), 8 + count);
            assert_eq!(&branch[..8], source.as_slice());
            assert_eq!(
                branch.digest_witness().unwrap(),
                super::super::transcript_messages_digest(&branch).unwrap()
            );
            assert_eq!(source.rows_stamp(), stamp);
            assert_eq!(source.digest().unwrap(), original);
        }
    }

    #[test]
    fn unseeded_accumulator_has_no_witness() {
        let messages = TranscriptMessages::from_vec(transcript(3));
        assert!(messages.digest_witness().is_none());
        assert!(messages.prefix_digest_witness(2).is_none());
    }

    #[test]
    fn replacement_invalidates_the_witness() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let _ = messages.digest().unwrap();
        let epoch = messages.mutation_epoch();
        messages.replace(transcript(2));
        assert!(messages.digest_witness().is_none());
        assert!(messages.mutation_epoch() > epoch);
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    #[test]
    fn in_place_mutation_invalidates_the_witness() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let _ = messages.digest().unwrap();
        messages.mutate_in_place()[0] = user("rewritten");
        assert!(messages.digest_witness().is_none());
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    #[test]
    fn unmutated_in_place_scan_keeps_the_witness() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let seeded = messages.digest().unwrap();
        let _buffer = messages.begin_in_place_scan();
        assert!(
            messages.digest_witness().is_none(),
            "a parked accumulator must not serve a witness"
        );
        messages.finish_in_place_scan(None);
        assert_eq!(messages.digest_witness(), Some(seeded));
    }

    #[test]
    fn mutated_in_place_scan_drops_the_witness() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let _ = messages.digest().unwrap();
        {
            let buffer = messages.begin_in_place_scan();
            buffer[1] = user("changed");
        }
        messages.finish_in_place_scan(Some(1));
        assert!(messages.digest_witness().is_none());
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    fn exact_row_prefix(
        messages: &[Message],
    ) -> crate::session_store::SessionMessageRowPrefixAccumulator {
        let rows = messages
            .iter()
            .map(serde_json::to_vec)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        crate::session_store::SessionMessageRowPrefixAccumulator::from_serialized_rows(&rows)
            .unwrap()
    }

    #[test]
    fn fresh_transcript_owns_exact_genesis_row_lineage() {
        let mut messages = TranscriptMessages::default();
        assert_eq!(
            messages.exact_row_prefix_at(0),
            Some(crate::session_store::SessionMessageRowPrefixAccumulator::empty())
        );

        messages.push(user("first"));
        assert_eq!(
            messages.exact_row_prefix_at(1),
            Some(exact_row_prefix(&messages)),
            "ordinary appends must extend fresh construction authority without a full rescan"
        );
    }

    #[test]
    fn committed_boundary_survives_appends_beside_graph_anchor_and_live_current() {
        let mut messages = TranscriptMessages::default();
        let graph_anchor = crate::session_store::SessionMessageRowPrefixAccumulator::empty();
        messages.push(user("committed"));
        let committed = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_prefix(committed.clone()));

        messages.push(user("live tail"));
        let current = exact_row_prefix(&messages);

        assert_eq!(messages.exact_row_prefix_at(0), Some(graph_anchor));
        assert_eq!(messages.exact_row_prefix_at(1), Some(committed));
        assert_eq!(messages.exact_row_prefix_at(2), Some(current));
        assert!(
            messages.exact_row_lineage_extends(
                &messages.exact_row_prefix_at(1).expect("committed boundary"),
                2,
            ),
            "ordinary successor preparation must accept the durable boundary beside the graph anchor"
        );
    }

    #[test]
    fn graph_replay_preflight_preserves_existing_committed_boundary() {
        let mut messages = TranscriptMessages::default();
        messages.push(user("committed predecessor"));
        let committed = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_prefix(committed.clone()));

        let rewritten = TranscriptMessages::from_vec(vec![user("rewritten endpoint")]);
        let graph_anchor = exact_row_prefix(&rewritten);
        let mut rewritten_with_tail = rewritten;
        rewritten_with_tail.push(user("live tail"));
        let live_current = exact_row_prefix(&rewritten_with_tail);

        messages.push(user("live tail"));
        assert!(messages.install_exact_row_lineage(graph_anchor.clone(), live_current.clone()));
        assert_ne!(graph_anchor, committed);
        assert_eq!(messages.exact_row_prefix_at(1), Some(committed));
        assert_eq!(messages.exact_row_prefix_at(2), Some(live_current));
    }

    #[test]
    fn suffix_only_in_place_scan_preserves_exact_durable_row_anchor() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        let anchor = exact_row_prefix(&messages[..2]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor.clone(), current.clone()));

        {
            let buffer = messages.begin_in_place_scan();
            buffer[2] = user("externalized suffix");
        }
        messages.finish_in_place_scan(Some(2));

        let rebuilt_current = exact_row_prefix(&messages);
        assert_eq!(messages.exact_row_prefix_at(2), Some(anchor));
        assert_ne!(
            rebuilt_current, current,
            "the rebuilt current-row prefix must bind the changed suffix"
        );
        assert_eq!(
            messages.exact_row_prefix_at(4),
            Some(rebuilt_current),
            "a suffix rewrite must rebuild the exact current-row prefix from the retained anchor"
        );
        assert!(
            messages.digest_witness().is_none(),
            "a suffix rewrite must invalidate the whole-transcript digest witness"
        );
    }

    #[test]
    fn in_place_scan_inside_exact_durable_prefix_drops_row_anchor() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        let anchor = exact_row_prefix(&messages[..2]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor, current));

        {
            let buffer = messages.begin_in_place_scan();
            buffer[1] = user("rewritten durable prefix");
        }
        messages.finish_in_place_scan(Some(1));

        assert!(messages.exact_row_prefix_at(2).is_none());
        assert!(messages.exact_row_prefix_at(4).is_none());
    }

    #[test]
    fn abandoned_in_place_scan_fails_safe() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let _ = messages.digest().unwrap();
        let buffer = messages.begin_in_place_scan();
        buffer[2] = user("changed");
        // No finish call: the parked midstate must never come back.
        assert!(messages.digest_witness().is_none());
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    /// A scan that never reported is over when the next one begins. It may
    /// have changed any row, so a later scan that reports no change brings
    /// back nothing that was parked for it.
    #[test]
    fn an_unmutated_scan_after_an_abandoned_one_brings_back_no_witness() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let before = messages.digest().unwrap();
        {
            let buffer = messages.begin_in_place_scan();
            buffer[2] = user("changed");
            // No finish call: the scan was dropped here.
        }
        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(None);

        let recomputed = super::super::transcript_messages_digest(&messages).unwrap();
        assert_ne!(before, recomputed, "the abandoned scan changed a row");
        assert_eq!(
            messages.digest_witness(),
            None,
            "nothing witnesses the rows the abandoned scan left"
        );
        assert_eq!(messages.digest().unwrap(), recomputed);
    }

    /// The scan after an abandoned one reports the lowest row it changed
    /// itself, which says nothing of the rows the abandoned scan changed:
    /// no exact row prefix and no verified entry row parked for the
    /// abandoned scan is kept on that report.
    #[test]
    fn a_mutating_scan_after_an_abandoned_one_keeps_nothing_parked_for_it() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        let anchor = exact_row_prefix(&messages[..2]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor, current));
        messages.record_verified_entry_rows(4);
        {
            let buffer = messages.begin_in_place_scan();
            buffer[0] = user("changed inside the anchored prefix");
            // No finish call: the scan was dropped here.
        }
        {
            let buffer = messages.begin_in_place_scan();
            buffer[3] = user("changed after the anchored prefix");
        }
        messages.finish_in_place_scan(Some(3));

        for count in [2_usize, 4] {
            if let Some(answered) = messages.exact_row_prefix_at(count as u64) {
                assert_eq!(
                    answered,
                    exact_row_prefix(&messages[..count]),
                    "the exact row prefix answered for {count} rows is not the prefix of the \
                     rows the buffer holds"
                );
            }
        }
        assert_eq!(
            messages.verified_entry_row_count(),
            0,
            "the abandoned scan changed the first row, so no row is still verified"
        );
    }

    /// A scan that never reported is resolved from its own lowest row when
    /// the next scan begins. A boundary below that row is kept and the
    /// prefix of all rows is derived from it again; a row verified at or
    /// above it is not kept, nor a digest witness of the rows before.
    #[test]
    fn an_unreported_scan_is_resolved_from_its_own_lowest_row() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        let anchor = exact_row_prefix(&messages[..2]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor.clone(), current));
        messages.record_verified_entry_rows(4);
        let _ = messages.digest().unwrap();
        {
            let buffer = messages.begin_in_place_scan_from(2);
            buffer[2] = user("changed after the anchored prefix");
            // No finish call: the scan was dropped here.
        }
        let _ = messages.begin_in_place_scan_from(4);
        messages.finish_in_place_scan(None);

        assert_eq!(
            messages.exact_row_prefix_at(2),
            Some(anchor),
            "the unreported scan changed no row of the anchored prefix"
        );
        assert_eq!(
            messages.exact_row_prefix_at(4),
            Some(exact_row_prefix(&messages)),
            "the prefix of all rows is derived from the kept boundary and the rows after it"
        );
        assert_eq!(
            messages.verified_entry_row_count(),
            2,
            "the rows the unreported scan could have changed are not still verified"
        );
        assert_eq!(messages.digest_witness(), None);
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );
    }

    /// A boundary the buffer is given after a scan was dropped, as an
    /// acknowledged commit installs one, is of the rows as they stand. The
    /// next scan's begin resolves the dropped scan and leaves that boundary
    /// in place. Here the boundary set aside for the dropped scan lay above
    /// that scan's lowest row: it is gone, and so is the older anchor.
    #[test]
    fn a_boundary_installed_after_a_dropped_scan_stands_through_its_resolution() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        let anchor = exact_row_prefix(&messages[..2]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor, current));
        {
            let buffer = messages.begin_in_place_scan_from(2);
            buffer[2] = user("changed after the anchored prefix");
            // No finish call: the scan was dropped here.
        }
        let installed = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_prefix(installed.clone()));
        assert_eq!(messages.committed_row_prefix_count(), Some(4));

        let _ = messages.begin_in_place_scan_from(4);
        messages.finish_in_place_scan(None);

        assert_eq!(
            messages.committed_row_prefix_count(),
            Some(4),
            "the boundary installed after the dropped scan is still the committed one"
        );
        assert_eq!(messages.exact_row_prefix_at(4), Some(installed));
        assert_eq!(
            messages.exact_row_prefix_at(2),
            None,
            "the anchor set aside for the dropped scan does not come back beside it"
        );
    }

    /// The same where the boundary set aside for the dropped scan lay below
    /// that scan's lowest row: the resolution would keep it, and it does
    /// not take the place of the boundary installed since.
    #[test]
    fn a_boundary_installed_after_a_dropped_scan_is_not_replaced_by_an_older_one() {
        let mut messages = TranscriptMessages::from_vec(transcript(2));
        assert!(messages.install_exact_row_prefix(exact_row_prefix(&messages)));
        messages.push(user("third"));
        messages.push(user("fourth"));
        assert_eq!(messages.committed_row_prefix_count(), Some(2));
        {
            let buffer = messages.begin_in_place_scan_from(2);
            buffer[2] = user("changed after the committed boundary");
            // No finish call: the scan was dropped here.
        }
        let installed = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_prefix(installed.clone()));
        assert_eq!(messages.committed_row_prefix_count(), Some(4));

        let _ = messages.begin_in_place_scan_from(4);
        messages.finish_in_place_scan(None);

        assert_eq!(
            messages.committed_row_prefix_count(),
            Some(4),
            "the boundary installed after the dropped scan is still the committed one"
        );
        assert_eq!(messages.exact_row_prefix_at(4), Some(installed));
        assert_eq!(
            messages.exact_row_prefix_at(2),
            None,
            "the older boundary does not come back beside it"
        );
    }

    /// A lineage the buffer is given after a scan was dropped, with its
    /// anchor below its current prefix, stands through the resolution in the
    /// same way: the anchor and the committed boundary are the installed
    /// ones. The buffer held no committed boundary when the lineage came
    /// (the one it had was set aside for the dropped scan), so the lineage's
    /// current prefix became the committed one, as it does for a buffer
    /// that never held one.
    #[test]
    fn a_lineage_installed_after_a_dropped_scan_stands_through_its_resolution() {
        let mut messages = TranscriptMessages::from_vec(transcript(2));
        assert!(messages.install_exact_row_prefix(exact_row_prefix(&messages)));
        messages.push(user("third"));
        messages.push(user("fourth"));
        assert_eq!(messages.committed_row_prefix_count(), Some(2));
        {
            let buffer = messages.begin_in_place_scan_from(3);
            buffer[3] = user("changed after the committed boundary");
            // No finish call: the scan was dropped here.
        }
        let anchor = exact_row_prefix(&messages[..3]);
        let current = exact_row_prefix(&messages);
        assert!(messages.install_exact_row_lineage(anchor.clone(), current.clone()));
        assert_eq!(messages.committed_row_prefix_count(), Some(4));

        let _ = messages.begin_in_place_scan_from(4);
        messages.finish_in_place_scan(None);

        assert_eq!(
            messages.exact_row_prefix_at(3),
            Some(anchor),
            "the anchor installed after the dropped scan is still the anchor"
        );
        assert_eq!(
            messages.committed_row_prefix_count(),
            Some(4),
            "the lineage's current prefix is still the committed boundary"
        );
        assert_eq!(messages.exact_row_prefix_at(4), Some(current));
        assert_eq!(
            messages.exact_row_prefix_at(2),
            None,
            "the older boundary does not come back beside them"
        );
    }

    /// A digest taken after a scan was dropped is of the rows as they
    /// stand, and the next scan's begin leaves its witness in place: a
    /// scan that then reports no change answers it without a recomputation.
    #[test]
    fn a_digest_taken_after_a_dropped_scan_stays_a_witness_through_its_resolution() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let _ = messages.digest().unwrap();
        {
            let buffer = messages.begin_in_place_scan_from(1);
            buffer[1] = user("changed");
            // No finish call: the scan was dropped here.
        }
        let taken = messages.digest().unwrap();
        assert_eq!(
            taken,
            super::super::transcript_messages_digest(&messages).unwrap()
        );

        let _ = messages.begin_in_place_scan_from(3);
        messages.finish_in_place_scan(None);

        assert_eq!(messages.digest_witness(), Some(taken));
    }

    /// The accumulator by itself drops what a scan parked and never
    /// reported on when the next scan begins, whoever calls it: a report of
    /// no change then has nothing to bring back.
    #[test]
    fn the_accumulator_drops_what_an_unreported_scan_parked_when_the_next_begins() {
        let messages = transcript(3);
        let mut accumulator = TranscriptDigestAccumulator::default();
        let before = accumulator.digest(&messages).unwrap();
        assert_eq!(accumulator.witness(&messages), Some(before));

        accumulator.begin_in_place_scan(0);
        // No report: the scan was dropped here.
        accumulator.begin_in_place_scan(0);
        assert!(!accumulator.finish_in_place_scan(None));

        assert_eq!(accumulator.witness(&messages), None);
    }

    /// A buffer answers a stamp no earlier rows answered at every seam
    /// that changes a row, and the stamp it answered before a scan once
    /// that scan reports no change.
    #[test]
    fn rows_stamp_changes_with_every_row_change_and_survives_an_unmutated_scan() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let mut seen = vec![messages.rows_stamp()];
        let mut changed = |messages: &TranscriptMessages, seam: &str| {
            let stamp = messages.rows_stamp();
            assert!(
                !seen.contains(&stamp),
                "{seam} answers a stamp no earlier rows answered"
            );
            seen.push(stamp);
        };

        messages.push(user("appended"));
        changed(&messages, "an append");
        messages.extend_batch(vec![user("a"), user("b")]);
        changed(&messages, "a batch append");
        messages.replace(transcript(2));
        changed(&messages, "a replacement");
        messages.mutate_in_place()[0] = user("rewritten");
        changed(&messages, "an in-place rewrite");
        {
            let buffer = messages.begin_in_place_scan();
            buffer[1] = user("scanned");
        }
        messages.finish_in_place_scan(Some(1));
        changed(&messages, "a scan that changed a row");
        assert!(messages.remove_row(0).is_some());
        changed(&messages, "a removal");

        // An empty batch appends nothing.
        let before = messages.rows_stamp();
        messages.extend_batch(Vec::new());
        assert_eq!(messages.rows_stamp(), before);

        // While a scan's verdict is open the buffer answers another
        // stamp; a scan that reports no change puts the earlier one back.
        let _ = messages.begin_in_place_scan();
        assert_ne!(messages.rows_stamp(), before);
        messages.finish_in_place_scan(None);
        assert_eq!(messages.rows_stamp(), before);
    }

    /// A scan that never reported (its future was dropped) may have changed
    /// a row. The buffer keeps the stamp that scan was given, a later
    /// scan that changes nothing keeps it too, and neither puts back the
    /// stamp of the rows before the first scan.
    #[test]
    fn an_abandoned_scan_never_puts_back_the_stamp_of_the_rows_before_it() {
        let mut messages = TranscriptMessages::from_vec(transcript(3));
        let before = messages.rows_stamp();
        {
            let buffer = messages.begin_in_place_scan();
            buffer[2] = user("changed");
        }
        let abandoned = messages.rows_stamp();
        assert_ne!(abandoned, before);

        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(None);
        assert_eq!(messages.rows_stamp(), abandoned);
    }

    /// A clone answers its source's stamp while both hold the same rows.
    /// Two clones that each append a different row hold different rows
    /// under the same mutation epoch and the same length: their stamps
    /// differ from each other and from the rows they were cloned at.
    #[test]
    fn clones_share_a_rows_stamp_until_one_changes_a_row() {
        let source = TranscriptMessages::from_vec(transcript(3));
        let mut left = source.clone();
        let mut right = source.clone();
        assert_eq!(left.rows_stamp(), source.rows_stamp());
        assert_eq!(right.rows_stamp(), source.rows_stamp());

        left.push(user("left"));
        right.push(user("right"));
        assert_eq!(
            left.mutation_epoch(),
            right.mutation_epoch(),
            "an append moves no epoch"
        );
        assert_eq!(left.len(), right.len());
        assert_ne!(left.rows_stamp(), right.rows_stamp());
        assert_ne!(left.rows_stamp(), source.rows_stamp());
        assert_ne!(right.rows_stamp(), source.rows_stamp());

        // Buffers made from equal rows are not clones: each draws its own.
        assert_ne!(
            TranscriptMessages::from_vec(transcript(3)).rows_stamp(),
            TranscriptMessages::from_vec(transcript(3)).rows_stamp()
        );
        assert_ne!(
            TranscriptMessages::default().rows_stamp(),
            TranscriptMessages::default().rows_stamp()
        );
    }

    /// A stamp is a fact of one buffer in one process and no part of what a
    /// session prints. Two sessions decoded from the same stored bytes hold
    /// two stamps and print the same Debug text.
    #[test]
    fn two_sessions_decoded_from_the_same_bytes_print_the_same_debug_text() {
        let mut stored = crate::Session::new();
        stored.push(user("the first row"));
        stored.push(user("the second row"));
        let document = serde_json::to_vec(&stored).unwrap();
        let first = crate::Session::decode_whole_blob_document(&document).unwrap();
        let second = crate::Session::decode_whole_blob_document(&document).unwrap();
        assert_ne!(
            first.session().transcript_rows_stamp(),
            second.session().transcript_rows_stamp(),
            "two buffers made in one process answer two stamps"
        );

        assert_eq!(
            format!("{:?}", first.session()),
            format!("{:?}", second.session()),
            "equal documents print equal text"
        );
    }

    #[test]
    fn boundary_ring_answers_prefix_queries_after_appends() {
        let mut messages = TranscriptMessages::from_vec(transcript(5));
        let boundary = messages.digest().unwrap();
        messages.extend_batch(vec![user("x"), user("y")]);
        assert_eq!(messages.prefix_digest_witness(5), Some(boundary));
        assert_eq!(
            messages.prefix_digest_witness(5).unwrap(),
            super::super::transcript_messages_digest(&messages[..5]).unwrap()
        );
        assert!(messages.prefix_digest_witness(4).is_none());
    }

    #[test]
    fn boundary_ring_is_bounded_and_dropped_on_invalidation() {
        let mut messages = TranscriptMessages::from_vec(Vec::new());
        for _ in 0..(BOUNDARY_RING_CAPACITY + 4) {
            messages.push(user("m"));
            let _ = messages.digest().unwrap();
        }
        let retained = (0..=(BOUNDARY_RING_CAPACITY + 4))
            .filter(|count| messages.prefix_digest_witness(*count).is_some())
            .count();
        assert!(
            retained <= BOUNDARY_RING_CAPACITY,
            "boundary ring grew past its bound: {retained}"
        );
        messages.mutate_in_place();
        assert_eq!(
            (0..=(BOUNDARY_RING_CAPACITY + 4))
                .filter(|count| messages.prefix_digest_witness(*count).is_some())
                .count(),
            0
        );
    }

    #[test]
    fn randomized_mutation_sequences_match_full_recompute() {
        // Deterministic pseudo-random walk over every typed mutator.
        let mut seed = 0x5eed_1234_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        for step in 0..200 {
            match next() % 6 {
                0 => messages.push(user(&format!("p{step}"))),
                1 => messages.extend_batch(vec![user(&format!("b{step}")), user("b2")]),
                2 => messages.replace(transcript(next() % 9)),
                3 => {
                    let buffer = messages.mutate_in_place();
                    if !buffer.is_empty() {
                        let index = next() % buffer.len();
                        buffer[index] = user(&format!("r{step}"));
                    }
                }
                4 => {
                    messages.begin_in_place_scan();
                    messages.finish_in_place_scan(None);
                }
                _ => {
                    let buffer = messages.begin_in_place_scan();
                    let mutated = if buffer.is_empty() {
                        None
                    } else {
                        let index = next() % buffer.len();
                        buffer[index] = user(&format!("s{step}"));
                        Some(index)
                    };
                    messages.finish_in_place_scan(mutated);
                }
            }
            assert_eq!(
                messages.digest().unwrap(),
                super::super::transcript_messages_digest(&messages).unwrap(),
                "step {step}"
            );
            let rows = messages
                .iter()
                .map(serde_json::to_vec)
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(
                messages.flat_row_prefix().unwrap(),
                SessionMessageRowPrefixAccumulator::from_serialized_rows(&rows).unwrap(),
                "typed rows at step {step}"
            );
            let count = messages.len();
            if count > 1 {
                messages.push(user("tail"));
                assert_eq!(
                    messages.prefix_digest_witness(count),
                    Some(super::super::transcript_messages_digest(&messages[..count]).unwrap()),
                    "prefix witness at step {step}"
                );
            }
        }
    }

    /// Verified entry rows belong to the rows themselves: appends keep them,
    /// a scan keeps the rows below the lowest index it changed, a row
    /// removal keeps the rows before it, and a replacement drops them all.
    #[test]
    fn verified_entry_rows_survive_appends_and_drop_with_other_mutations() {
        let mut messages = TranscriptMessages::from_vec(transcript(4));
        assert_eq!(messages.verified_entry_row_count(), 0);
        messages.record_verified_entry_rows(4);
        messages.record_verified_entry_rows(2);
        messages.record_verified_entry_rows(9);
        assert_eq!(
            messages.verified_entry_row_count(),
            4,
            "the count never goes back and never passes the buffer"
        );

        messages.push(user("m4"));
        assert_eq!(messages.verified_entry_row_count(), 4);
        let clone = messages.clone();

        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(None);
        assert_eq!(messages.verified_entry_row_count(), 4);
        let _ = messages.begin_in_place_scan();
        messages.finish_in_place_scan(Some(2));
        assert_eq!(messages.verified_entry_row_count(), 2);

        messages.record_verified_entry_rows(5);
        // The row itself, as the buffer holds it: a fresh row of the same
        // text carries another timestamp.
        let row_3 = messages[3].clone();
        assert_eq!(messages.remove_row(3), Some(row_3));
        assert_eq!(messages.verified_entry_row_count(), 3);
        assert_eq!(
            messages.digest().unwrap(),
            super::super::transcript_messages_digest(&messages).unwrap()
        );

        messages.replace(transcript(4));
        assert_eq!(messages.verified_entry_row_count(), 0);
        assert_eq!(clone.verified_entry_row_count(), 4, "a clone keeps its own");
    }
}
