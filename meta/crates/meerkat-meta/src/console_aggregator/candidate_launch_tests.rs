//! What the Console of a launch that does not speak for its composition (a
//! candidate) leaves to the launch that does.
//!
//! The rows call the aggregator's own functions over an in-memory log that
//! counts what is written to it.

#![allow(clippy::expect_used)]

use super::tests::{
    CountingConsoleLogStore, ScriptedHistoryRead, build_stress_runtime_as,
    commit_fixture_session_boundary, registration_test_page, registration_test_target,
    runtime_entry_for_test,
};
use super::*;
use crate::mob_composition_manifest::CompositionAuthority;

/// What one pass over a session's history did.
#[derive(Debug, PartialEq, Eq)]
struct Pass {
    /// Whether the pass ended without an error.
    ended_ok: bool,
    /// The reads of the session's history the pass made.
    history_reads: usize,
    /// The source positions the pass wrote to the log.
    positions_written: usize,
    /// The frames the log holds after the pass.
    frames: usize,
}

/// One pass over the history of a session with a committed boundary and one
/// message to read, for the registration of a launch of `authority`: the
/// pass a read of the identity list, or of one identity, through the Console
/// asks for.
async fn one_history_pass(authority: CompositionAuthority) -> Pass {
    let durable: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let (_temp, runtime, service) =
        build_stress_runtime_as(0, Duration::ZERO, Some(durable.clone()), authority).await;
    let store = Arc::new(CountingConsoleLogStore::new());
    let aggregator = MetaConsoleAggregator::new(store.clone());
    let session = meerkat_core::types::SessionId::new();
    commit_fixture_session_boundary(durable.as_ref(), &session.to_string(), "committed").await;
    let entry = runtime_entry_for_test("candidate-history-pass", &runtime);
    aggregator
        .inner
        .runtimes
        .write()
        .expect("registry")
        .insert(entry.runtime_key.clone(), entry.clone());
    service.script_history([ScriptedHistoryRead {
        page: Some(registration_test_page(
            &session,
            "A notice the session's history holds.",
        )),
        gate: None,
    }]);
    let reads_before = service.read_calls();
    let ended_ok = backfill_one_session_history(
        aggregator.inner.clone(),
        registration_test_target(entry, &session),
        true,
    )
    .await
    .is_ok();
    let frames = aggregator
        .store()
        .query_frames(ConsoleTimelineQuery {
            limit: 100,
            ..Default::default()
        })
        .await
        .expect("the log's frames")
        .frames
        .len();
    let pass = Pass {
        ended_ok,
        history_reads: service.read_calls() - reads_before,
        positions_written: store.record_watermark_calls(),
        frames,
    };
    let _ = runtime.mob_handle().stop().await;
    pass
}

/// A pass over a session's history reads nothing and writes nothing for a
/// candidate launch, whoever asked for it: the frames of a session's history
/// and the session's position are the authoritative launch's to write, into
/// the log it runs from. The same pass for the launch that speaks for the
/// composition reads the session's history once, writes the session's
/// position and leaves the history's frames in the log: that is what the
/// candidate's pass leaves undone.
#[tokio::test]
async fn a_session_history_pass_reads_and_writes_nothing_for_a_candidate_launch() {
    let of_the_launch_that_speaks = one_history_pass(CompositionAuthority::Authoritative).await;
    assert_eq!(
        of_the_launch_that_speaks,
        Pass {
            ended_ok: true,
            history_reads: 1,
            positions_written: 1,
            frames: 2,
        },
        "control: the pass of the launch that speaks reads the session's history and writes \
         its position and its frames"
    );

    let of_the_candidate = one_history_pass(CompositionAuthority::NonAuthoritative).await;
    assert_eq!(
        of_the_candidate,
        Pass {
            ended_ok: true,
            history_reads: 0,
            positions_written: 0,
            frames: 0,
        },
        "a candidate launch's pass over a session's history read or wrote"
    );
}
