//! Static observability for document-sized serialization and digest work.
//!
//! These counters describe cost only. They carry no persistence authority and
//! are deliberately separate from the released 0.8.10 proof importer.

use std::cell::Cell;

thread_local! {
    static CONTENT_DIGEST_COMPUTATIONS: Cell<u64> = const { Cell::new(0) };
    static CONTENT_DIGEST_BYTES: Cell<u64> = const { Cell::new(0) };
    static CURRENT_DIGEST_SITE: Cell<usize> = const { Cell::new(DIGEST_SITE_OTHER) };
}

#[doc(hidden)]
#[must_use]
pub fn session_content_digest_computations() -> u64 {
    CONTENT_DIGEST_COMPUTATIONS.with(Cell::get)
}

pub(crate) fn record_content_digest_computation() {
    CONTENT_DIGEST_COMPUTATIONS.with(|count| count.set(count.get().saturating_add(1)));
}

#[doc(hidden)]
#[must_use]
pub fn session_content_digest_bytes() -> u64 {
    CONTENT_DIGEST_BYTES.with(Cell::get)
}

pub(crate) fn record_content_digest_bytes(bytes: u64) {
    CONTENT_DIGEST_BYTES.with(|count| count.set(count.get().saturating_add(bytes)));
    GLOBAL_CONTENT_DIGEST_BYTES.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
    DIGEST_SITE_BYTES[CURRENT_DIGEST_SITE.with(Cell::get)]
        .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
}

static GLOBAL_CONTENT_DIGEST_BYTES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

#[doc(hidden)]
#[must_use]
pub fn global_session_content_digest_bytes() -> u64 {
    GLOBAL_CONTENT_DIGEST_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

static GLOBAL_SESSION_ENCODE_BYTES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

#[doc(hidden)]
pub fn record_session_encode_bytes(bytes: u64) {
    GLOBAL_SESSION_ENCODE_BYTES.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
}

#[doc(hidden)]
#[must_use]
pub fn global_session_encode_bytes() -> u64 {
    GLOBAL_SESSION_ENCODE_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

static REWRITE_RECORD_BODY_DECODES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

thread_local! {
    // The same count scoped to the calling thread, so a caller can attribute
    // decodes to its own synchronous work while other threads decode too.
    static REWRITE_RECORD_BODY_DECODES_ON_THREAD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn record_rewrite_record_body_decode() {
    REWRITE_RECORD_BODY_DECODES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    REWRITE_RECORD_BODY_DECODES_ON_THREAD.with(|count| count.set(count.get() + 1));
}

#[doc(hidden)]
#[must_use]
pub fn rewrite_record_body_decodes() -> u64 {
    REWRITE_RECORD_BODY_DECODES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Rewrite-record body decodes performed by the current thread.
///
/// The process-wide [`rewrite_record_body_decodes`] moves whenever any thread
/// decodes a body; an assertion that a particular synchronous read performed
/// no decode has to look at its own thread, or a parallel test that decodes
/// a record fails it (as the Bazel unit lane did on 2026-09-23).
#[doc(hidden)]
#[must_use]
pub fn rewrite_record_body_decodes_on_this_thread() -> u64 {
    REWRITE_RECORD_BODY_DECODES_ON_THREAD.with(std::cell::Cell::get)
}

static GLOBAL_WHOLE_BLOB_DECODES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static GLOBAL_WHOLE_BLOB_DECODE_BYTES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static GLOBAL_TRANSCRIPT_GRAPH_VALIDATIONS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// WholeBlob decodes per decoded session, for tests: the process-wide count
/// moves whenever any test decodes, and a store may decode on a blocking
/// worker thread, so neither the global nor a thread-local count can
/// attribute decodes to one test. Each test's sessions are its own.
#[cfg(any(test, feature = "test-support"))]
static WHOLE_BLOB_DECODES_BY_SESSION: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<crate::types::SessionId, u64>>,
> = std::sync::LazyLock::new(Default::default);

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn record_whole_blob_session_decode(session_id: &crate::types::SessionId) {
    *WHOLE_BLOB_DECODES_BY_SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(session_id.clone())
        .or_default() += 1;
}

/// Successful WholeBlob decodes of documents of `session_id`, on any thread
/// (test support only).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[must_use]
pub fn whole_blob_decodes_of_session(session_id: &crate::types::SessionId) -> u64 {
    WHOLE_BLOB_DECODES_BY_SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .copied()
        .unwrap_or(0)
}

thread_local! {
    // The same count scoped to the calling thread, so a test can attribute
    // decodes to its own work while parallel tests decode too.
    static WHOLE_BLOB_DECODES_ON_THREAD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn record_whole_blob_decode(bytes: u64) {
    GLOBAL_WHOLE_BLOB_DECODES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    GLOBAL_WHOLE_BLOB_DECODE_BYTES.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
    WHOLE_BLOB_DECODES_ON_THREAD.with(|count| count.set(count.get() + 1));
}

/// Full session-document decodes performed by the current thread.
///
/// The process-wide [`global_whole_blob_decodes`] moves whenever any thread
/// decodes; an assertion about the decodes of one piece of work running on
/// one thread (a current-thread test runtime) has to look at its own thread,
/// or a parallel test that decodes fails it.
#[doc(hidden)]
#[must_use]
pub fn whole_blob_decodes_on_this_thread() -> u64 {
    WHOLE_BLOB_DECODES_ON_THREAD.with(std::cell::Cell::get)
}

/// Full session-document decodes (`Session::from_persisted_bytes`, which
/// every WholeBlob body read and snapshot commit goes through) performed by
/// this process. Each one parses the whole document and validates and
/// replays its rewrite graph.
#[doc(hidden)]
#[must_use]
pub fn global_whole_blob_decodes() -> u64 {
    GLOBAL_WHOLE_BLOB_DECODES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Serialized bytes of every full session-document decode.
#[doc(hidden)]
#[must_use]
pub fn global_whole_blob_decode_bytes() -> u64 {
    GLOBAL_WHOLE_BLOB_DECODE_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn record_transcript_graph_validation() {
    GLOBAL_TRANSCRIPT_GRAPH_VALIDATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Full transcript rewrite-graph validations performed by this process.
#[doc(hidden)]
#[must_use]
pub fn global_transcript_graph_validations() -> u64 {
    GLOBAL_TRANSCRIPT_GRAPH_VALIDATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

/// A pass over every row of a transcript, or of a projection of one, that
/// the agent makes while it prepares a model call. Each costs time in
/// proportion to the transcript, so the counts say how the fixed work of a
/// model call grows with history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TranscriptPass {
    /// A model boundary projection: the model's view of every row.
    BoundaryProjection,
    /// A copy of every row, made inside a model boundary projection.
    BoundaryCopy,
    /// A pressure estimate (tokens and request bytes) of every row.
    PressureEstimate,
    /// The assistant rows a pressure estimate serialized to take their
    /// length: the part of an estimate whose cost follows the bytes of the
    /// transcript. Its rows are assistant rows, not transcript rows.
    AssistantRowSerialization,
    /// A walk of every row for the tool application observations.
    ObservationWalk,
}

impl TranscriptPass {
    #[cfg(test)]
    const KINDS: usize = 5;

    #[cfg(test)]
    const fn index(self) -> usize {
        match self {
            Self::BoundaryProjection => 0,
            Self::BoundaryCopy => 1,
            Self::PressureEstimate => 2,
            Self::ObservationWalk => 3,
            Self::AssistantRowSerialization => 4,
        }
    }
}

/// How often a kind of [`TranscriptPass`] ran, and over how many rows in all.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TranscriptPassCount {
    pub(crate) passes: u64,
    pub(crate) rows: u64,
}

#[cfg(test)]
impl TranscriptPassCount {
    /// What was counted since `earlier`.
    pub(crate) fn since(self, earlier: Self) -> Self {
        Self {
            passes: self.passes - earlier.passes,
            rows: self.rows - earlier.rows,
        }
    }
}

#[cfg(test)]
thread_local! {
    // Counted on the calling thread: a test on a current-thread runtime
    // attributes the passes of its own run while parallel tests make theirs.
    static TRANSCRIPT_PASSES: [Cell<TranscriptPassCount>; TranscriptPass::KINDS] = const {
        [const { Cell::new(TranscriptPassCount { passes: 0, rows: 0 }) }; TranscriptPass::KINDS]
    };
    // How many pauses of the counting are open on the calling thread.
    static TRANSCRIPT_PASS_COUNTING_PAUSES: Cell<u32> = const { Cell::new(0) };
}

/// Count one `pass` over `rows` rows. Only a test build keeps the count: the
/// counts are a measure for tests, not a fact the runtime reads.
#[inline]
pub(crate) fn record_transcript_pass(pass: TranscriptPass, rows: usize) {
    #[cfg(test)]
    count_transcript_pass(pass, rows);
    #[cfg(not(test))]
    let _ = (pass, rows);
}

#[cfg(test)]
fn count_transcript_pass(pass: TranscriptPass, rows: usize) {
    if TRANSCRIPT_PASS_COUNTING_PAUSES.with(Cell::get) != 0 {
        return;
    }
    TRANSCRIPT_PASSES.with(|counts| {
        let count = &counts[pass.index()];
        let TranscriptPassCount {
            passes,
            rows: counted,
        } = count.get();
        count.set(TranscriptPassCount {
            passes: passes.saturating_add(1),
            rows: counted.saturating_add(rows as u64),
        });
    });
}

/// The passes of kind `pass` the current thread made so far.
#[cfg(test)]
pub(crate) fn transcript_passes_on_this_thread(pass: TranscriptPass) -> TranscriptPassCount {
    TRANSCRIPT_PASSES.with(|counts| counts[pass.index()].get())
}

/// Passes the current thread makes are not counted while this is alive.
///
/// A test build repeats a pass to check a result that was taken instead of
/// computed again. That repetition is verification scaffolding: counted, it
/// would put back into the counts the very pass the checked code saved.
#[cfg(test)]
pub(crate) struct TranscriptPassCountingPause(());

/// Stop counting the passes of the current thread until the returned pause
/// is dropped.
#[cfg(test)]
pub(crate) fn pause_transcript_pass_counting() -> TranscriptPassCountingPause {
    TRANSCRIPT_PASS_COUNTING_PAUSES.with(|pauses| pauses.set(pauses.get().saturating_add(1)));
    TranscriptPassCountingPause(())
}

#[cfg(test)]
impl Drop for TranscriptPassCountingPause {
    fn drop(&mut self) {
        TRANSCRIPT_PASS_COUNTING_PAUSES.with(|pauses| pauses.set(pauses.get().saturating_sub(1)));
    }
}

pub(crate) const DIGEST_SITE_COUNT: usize = 6;
pub(crate) const DIGEST_SITE_OTHER: usize = 0;
pub(crate) const DIGEST_SITE_DECODE: usize = 1;
pub(crate) const DIGEST_SITE_ENCODE: usize = 2;
pub(crate) const DIGEST_SITE_REWRITE_CHAIN_WALK: usize = 3;
pub(crate) const DIGEST_SITE_APPEND_GUARD: usize = 4;
pub(crate) const DIGEST_SITE_BOUNDARY_GUARD: usize = 5;

#[doc(hidden)]
pub const DIGEST_SITE_LABELS: [&str; DIGEST_SITE_COUNT] = [
    "other",
    "decode",
    "encode",
    "rewrite-chain-walk",
    "append-guard",
    "boundary-guard",
];

static DIGEST_SITE_BYTES: [std::sync::atomic::AtomicU64; DIGEST_SITE_COUNT] =
    [const { std::sync::atomic::AtomicU64::new(0) }; DIGEST_SITE_COUNT];

#[doc(hidden)]
#[must_use]
pub fn digest_site_bytes() -> [u64; DIGEST_SITE_COUNT] {
    std::array::from_fn(|site| DIGEST_SITE_BYTES[site].load(std::sync::atomic::Ordering::Relaxed))
}

pub(crate) struct DigestSiteScope(usize);

impl Drop for DigestSiteScope {
    fn drop(&mut self) {
        CURRENT_DIGEST_SITE.with(|site| site.set(self.0));
    }
}

pub(crate) fn enter_digest_site(site: usize) -> DigestSiteScope {
    CURRENT_DIGEST_SITE.with(|current| {
        let enclosing = current.get();
        current.set(site);
        DigestSiteScope(enclosing)
    })
}

pub(crate) fn write_canonical_json(
    value: &serde_json::Value,
    output: &mut Vec<u8>,
) -> Result<(), serde_json::Error> {
    match value {
        serde_json::Value::Null => output.extend_from_slice(b"null"),
        serde_json::Value::Bool(value) => {
            output.extend_from_slice(if *value { b"true" } else { b"false" });
        }
        serde_json::Value::Number(value) => serde_json::to_writer(&mut *output, value)?,
        serde_json::Value::String(value) => {
            serde_json::to_writer(&mut *output, value)?;
        }
        serde_json::Value::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                write_canonical_json(value, output)?;
            }
            output.push(b']');
        }
        serde_json::Value::Object(values) => {
            output.push(b'{');
            // The default map iterates in key order. With preserve_order
            // enabled by another crate, sort only where the order differs.
            let mut first = true;
            let write_entry = |(key, value): (&String, &serde_json::Value)| {
                if !first {
                    output.push(b',');
                }
                first = false;
                serde_json::to_writer(&mut *output, key)?;
                output.push(b':');
                write_canonical_json(value, output)
            };
            if values.keys().is_sorted() {
                values.iter().try_for_each(write_entry)?;
            } else {
                let mut entries = values.iter().collect::<Vec<_>>();
                entries.sort_unstable_by_key(|(key, _)| *key);
                entries.into_iter().try_for_each(write_entry)?;
            }
            output.push(b'}');
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::{
        TranscriptPass, TranscriptPassCount, pause_transcript_pass_counting,
        record_transcript_pass, transcript_passes_on_this_thread,
    };

    #[test]
    fn canonical_json_appends_sorted_nested_values_without_changing_scalar_spelling()
    -> Result<(), serde_json::Error> {
        let value = serde_json::json!({
            "z": [null, false, true, {"z": 1.25, "a": -0.0}],
            "a": {"z": i64::MIN, "b": u64::MAX, "a": "line\n\"α"},
        });
        let mut bytes = b"prefix:".to_vec();
        super::write_canonical_json(&value, &mut bytes)?;
        assert_eq!(
            bytes,
            r#"prefix:{"a":{"a":"line\n\"α","b":18446744073709551615,"z":-9223372036854775808},"z":[null,false,true,{"a":-0.0,"z":1.25}]}"#.as_bytes(),
        );
        Ok(())
    }

    /// A pass is counted under its own kind, with its rows, on the thread
    /// that made it: a test reads what its own work did while other threads
    /// do theirs. A pass made while the counting is paused is not counted.
    #[test]
    fn transcript_passes_are_counted_by_kind_on_the_calling_thread() {
        let walks = transcript_passes_on_this_thread(TranscriptPass::ObservationWalk);
        let copies = transcript_passes_on_this_thread(TranscriptPass::BoundaryCopy);

        record_transcript_pass(TranscriptPass::ObservationWalk, 7);
        record_transcript_pass(TranscriptPass::ObservationWalk, 5);
        std::thread::spawn(|| record_transcript_pass(TranscriptPass::ObservationWalk, 100))
            .join()
            .expect("the other thread counts its own pass");
        {
            let _pause = pause_transcript_pass_counting();
            record_transcript_pass(TranscriptPass::ObservationWalk, 9);
        }

        assert_eq!(
            transcript_passes_on_this_thread(TranscriptPass::ObservationWalk).since(walks),
            TranscriptPassCount {
                passes: 2,
                rows: 12
            }
        );
        assert_eq!(
            transcript_passes_on_this_thread(TranscriptPass::BoundaryCopy).since(copies),
            TranscriptPassCount::default()
        );

        record_transcript_pass(TranscriptPass::ObservationWalk, 1);
        assert_eq!(
            transcript_passes_on_this_thread(TranscriptPass::ObservationWalk).since(walks),
            TranscriptPassCount {
                passes: 3,
                rows: 13
            },
            "the counting goes on once the pause is over"
        );
    }
}
