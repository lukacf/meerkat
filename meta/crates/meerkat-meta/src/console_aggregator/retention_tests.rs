//! Retention of the console log by age.
//!
//! A host that declares nothing keeps every frame. A host that declares a
//! retention has its log's removable frames removed from the old end, in
//! runs: a frame goes once it, and every removable frame stored before it,
//! is older than the retention. The frames a person looks back for stay
//! however old they are: a send record, a private reply, an agent lifecycle
//! record, an app locator and the record of each run. The session-history
//! projection keeps to the same cutoff, so a transcript row a run removed
//! is not stored again. A candidate launch removes nothing.
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::Path;

use super::*;

type Failure = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), Failure>;

const RUNTIME: &str = "retention-runtime";
const IDENTITY: &str = "worker";
const HOUR_MS: u64 = 60 * 60 * 1_000;
/// The time the store rows run at.
const NOW_MS: u64 = 1_800_000_000_000;
/// A time older than the retention the rows declare.
const OLD_MS: u64 = NOW_MS - 2 * HOUR_MS;
/// A time inside the retention the rows declare.
const RECENT_MS: u64 = NOW_MS - 60_000;
/// The key every record of a run begins with.
const RECORD_KEY: &str = "console-log-pruned:";

fn hour() -> ConsoleLogRetention {
    ConsoleLogRetention::from_millis(HOUR_MS).expect("one hour is the shortest retention")
}

fn both_stores() -> ConsoleLogResult<[Arc<dyn ConsoleLogStore>; 2]> {
    Ok([
        Arc::new(SqliteConsoleLogStore::in_memory()?),
        Arc::new(InMemoryConsoleLogStore::new()),
    ])
}

fn frame(
    key: &str,
    kind: &str,
    source: ConsoleFrameSourceKind,
    status: ConsoleFrameStatus,
    timestamp_ms: u64,
) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: key.to_string(),
        timestamp_ms,
        runtime_key: RUNTIME.to_string(),
        identity: IDENTITY.to_string(),
        conversation_id: Some(IDENTITY.to_string()),
        session_id: None,
        kind: kind.to_string(),
        status,
        payload: json!({ "key": key }),
        source: ConsoleFrameSource {
            member_provenance: None,
            kind: source,
            source_cursor: None,
        },
        source_event_id: None,
        interaction_id: None,
        turn_id: None,
        run_id: None,
        parent_frame_id: None,
        caused_by_frame_id: None,
    }
}

/// A complete assistant text row of the live event stream stamped
/// `timestamp_ms`: a frame retention removes.
fn event(key: &str, timestamp_ms: u64) -> NewConsoleFrame {
    frame(
        key,
        "text_complete",
        ConsoleFrameSourceKind::ConsoleEvent,
        ConsoleFrameStatus::Delivered,
        timestamp_ms,
    )
}

/// A settled send record stamped `timestamp_ms`: a frame retention keeps.
fn send(key: &str, timestamp_ms: u64) -> NewConsoleFrame {
    frame(
        key,
        "user_input",
        ConsoleFrameSourceKind::Send,
        ConsoleFrameStatus::Completed,
        timestamp_ms,
    )
}

/// The kinds retention removes once they are old, each with the source that
/// writes it. A temporary member's spawn and retire rows and the records of
/// a member's kickoff are among them, and so is the transcript row of what a
/// person wrote, which has the kind of a send record and is none.
fn removable_kinds() -> Vec<(&'static str, ConsoleFrameSourceKind)> {
    vec![
        ("text_delta", ConsoleFrameSourceKind::ConsoleEvent),
        ("text_complete", ConsoleFrameSourceKind::ConsoleEvent),
        ("tool_result_received", ConsoleFrameSourceKind::ConsoleEvent),
        (
            "tool_execution_completed",
            ConsoleFrameSourceKind::ConsoleEvent,
        ),
        ("run_started", ConsoleFrameSourceKind::ConsoleEvent),
        ("member_spawned", ConsoleFrameSourceKind::ConsoleEvent),
        ("member_retired", ConsoleFrameSourceKind::ConsoleEvent),
        (
            "member_kickoff_updated",
            ConsoleFrameSourceKind::ConsoleEvent,
        ),
        ("text_complete", ConsoleFrameSourceKind::SessionHistory),
        (
            "tool_execution_completed",
            ConsoleFrameSourceKind::SessionHistory,
        ),
        ("user_input", ConsoleFrameSourceKind::SessionHistory),
        (
            "runtime_notice_snapshot",
            ConsoleFrameSourceKind::SessionHistory,
        ),
        (
            "assistant_history_snapshot",
            ConsoleFrameSourceKind::SessionHistory,
        ),
        ("frame_updated", ConsoleFrameSourceKind::Synthetic),
        ("replay_unavailable", ConsoleFrameSourceKind::Synthetic),
    ]
}

/// The frames retention keeps however old they are, each with the source
/// that writes it and a status.
fn kept_kinds() -> Vec<(&'static str, ConsoleFrameSourceKind, ConsoleFrameStatus)> {
    vec![
        (
            "user_input",
            ConsoleFrameSourceKind::Send,
            ConsoleFrameStatus::Completed,
        ),
        (
            "user_input",
            ConsoleFrameSourceKind::Send,
            ConsoleFrameStatus::Accepted,
        ),
        (
            "private_reply",
            ConsoleFrameSourceKind::Synthetic,
            ConsoleFrameStatus::Completed,
        ),
        (
            "identity_respawned",
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameStatus::Delivered,
        ),
        (
            "identity_retired",
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameStatus::Delivered,
        ),
        (
            "identity_reset",
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameStatus::Delivered,
        ),
        (
            "identity_deleted",
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameStatus::Delivered,
        ),
        // The marker a launch's console events open with.
        (
            "runtime_bootstrapped",
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameStatus::Delivered,
        ),
        (
            "mcp_app",
            ConsoleFrameSourceKind::ToolApplication,
            ConsoleFrameStatus::Completed,
        ),
        // An app locator the session-history pass derived.
        (
            "mcp_app",
            ConsoleFrameSourceKind::SessionHistory,
            ConsoleFrameStatus::Completed,
        ),
    ]
}

/// The keys of what [`seed`] stores, by what a run at [`NOW_MS`] does with
/// each.
struct Seeded {
    old_removable: Vec<String>,
    old_kept: Vec<String>,
    recent: Vec<String>,
}

/// Store, in this order, an old frame of every removable kind, an old frame
/// of every kept kind and a recent frame of every removable kind.
async fn seed(store: &dyn ConsoleLogStore) -> ConsoleLogResult<Seeded> {
    let mut seeded = Seeded {
        old_removable: Vec::new(),
        old_kept: Vec::new(),
        recent: Vec::new(),
    };
    for (index, (kind, source)) in removable_kinds().into_iter().enumerate() {
        let old = format!("old-{index}-{kind}");
        store
            .append_if_absent(frame(
                &old,
                kind,
                source,
                ConsoleFrameStatus::Delivered,
                OLD_MS,
            ))
            .await?;
        seeded.old_removable.push(old);
    }
    for (index, (kind, source, status)) in kept_kinds().into_iter().enumerate() {
        let kept = format!("kept-{index}-{kind}");
        store
            .append_if_absent(frame(&kept, kind, source, status, OLD_MS))
            .await?;
        seeded.old_kept.push(kept);
    }
    for (index, (kind, source)) in removable_kinds().into_iter().enumerate() {
        let recent = format!("recent-{index}-{kind}");
        store
            .append_if_absent(frame(
                &recent,
                kind,
                source,
                ConsoleFrameStatus::Delivered,
                RECENT_MS,
            ))
            .await?;
        seeded.recent.push(recent);
    }
    Ok(seeded)
}

/// Every frame of the default mob the store holds, oldest first.
async fn stored(store: &dyn ConsoleLogStore) -> ConsoleLogResult<Vec<ConsoleFrame>> {
    let mut frames = Vec::new();
    let mut after = None;
    loop {
        let page = store
            .query_frames(ConsoleTimelineQuery {
                identity: None,
                mob_id: None,
                conversation_id: None,
                after,
                limit: 1_000,
            })
            .await?;
        if page.frames.is_empty() {
            return Ok(frames);
        }
        after = page.next_cursor.clone();
        frames.extend(page.frames);
        if after.is_none() {
            return Ok(frames);
        }
    }
}

fn keys(frames: &[ConsoleFrame]) -> Vec<String> {
    frames
        .iter()
        .map(|frame| frame.dedupe_key.clone())
        .collect()
}

/// The keys of the frames the store holds, the records of runs left out.
async fn keys_beside_the_records(store: &dyn ConsoleLogStore) -> ConsoleLogResult<Vec<String>> {
    Ok(keys(&stored(store).await?)
        .into_iter()
        .filter(|key| !key.starts_with(RECORD_KEY))
        .collect())
}

fn records(frames: &[ConsoleFrame]) -> Vec<&ConsoleFrame> {
    frames
        .iter()
        .filter(|frame| frame.kind == CONSOLE_LOG_PRUNED_FRAME_KIND)
        .collect()
}

/// A console over `store` that declares a retention of one hour and
/// removes.
fn removing(store: &Arc<dyn ConsoleLogStore>) -> ConsoleLogResult<MetaConsoleAggregator> {
    let aggregator = MetaConsoleAggregator::new(store.clone());
    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove)?;
    Ok(aggregator)
}

/// One run of `aggregator` at `now_ms`. A console that declares a retention
/// answers what its run did.
async fn run_at(
    aggregator: &MetaConsoleAggregator,
    now_ms: u64,
) -> Result<ConsoleLogRetentionRun, Failure> {
    let run = aggregator.run_log_retention(now_ms).await?;
    assert!(
        run.is_some(),
        "a console log that declares a retention is run"
    );
    run.ok_or_else(|| "asserted above".into())
}

/// One step over `store`. Both bundled stores remove frames by age.
async fn step(
    store: &dyn ConsoleLogStore,
    prune: &ConsoleLogPrune,
) -> ConsoleLogResult<ConsoleLogPruned> {
    let done = store.remove_frames_older_than(prune).await;
    assert!(
        done.is_ok(),
        "a bundled console log store removes frames by age: {:?}",
        done.as_ref().err()
    );
    done
}

/// A step of a run at [`NOW_MS`] with a retention of one hour that removes
/// at most `limit` frames and writes into the record `key` names.
fn removal(limit: usize, key: &str) -> ConsoleLogPrune {
    ConsoleLogPrune::removal(
        NOW_MS - HOUR_MS,
        NOW_MS,
        limit,
        ConsoleLogPruneMarker::new(format!("{RECORD_KEY}{key}"), RUNTIME, NOW_MS, HOUR_MS),
    )
}

/// A log whose host declares no retention keeps every frame, however old,
/// and a run over it does nothing and leaves no record: exactly what a
/// console log did before a retention could be declared.
#[tokio::test]
async fn a_log_that_declares_no_retention_keeps_every_frame() -> TestResult {
    for store in both_stores()? {
        let aggregator = MetaConsoleAggregator::new(store.clone());
        seed(store.as_ref()).await?;
        let before = stored(store.as_ref()).await?;

        assert_eq!(aggregator.log_retention(), None);
        assert_eq!(aggregator.run_log_retention(NOW_MS).await?, None);

        assert_eq!(stored(store.as_ref()).await?, before);
        assert!(records(&before).is_empty(), "no run, no record");
    }
    Ok(())
}

/// A run removes the old frames of the kinds retention removes: live event
/// frames (a temporary member's spawn and retire rows among them),
/// transcript rows, the two snapshot kinds, update markers and gap markers.
/// It keeps every frame inside the retention, and keeps a send record
/// (settled or not), a private reply, an agent lifecycle record and an app
/// locator however old they are, each under the cursor it had.
#[tokio::test]
async fn a_run_removes_the_old_frames_of_the_removable_kinds_and_keeps_the_rest() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        assert_eq!(aggregator.log_retention(), Some(hour()));
        let seeded = seed(store.as_ref()).await?;
        let before: BTreeMap<String, ConsoleCursor> = stored(store.as_ref())
            .await?
            .into_iter()
            .map(|frame| (frame.dedupe_key, frame.cursor))
            .collect();

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.cutoff_ms, NOW_MS - HOUR_MS);
        assert_eq!(run.removed, seeded.old_removable.len() as u64);
        assert_eq!(
            run.would_remove, None,
            "a launch that removes takes no census"
        );

        let after = stored(store.as_ref()).await?;
        let left = keys(&after);
        for key in &seeded.old_removable {
            assert!(
                !left.contains(key),
                "{key} is older than the retention and goes"
            );
        }
        for key in seeded.old_kept.iter().chain(&seeded.recent) {
            let frame = after
                .iter()
                .find(|frame| &frame.dedupe_key == key)
                .ok_or_else(|| format!("{key} is kept"))?;
            assert_eq!(
                Some(&frame.cursor),
                before.get(key),
                "{key} keeps its cursor"
            );
        }
    }
    Ok(())
}

/// A frame is removed once it, and every removable frame stored before it,
/// is older than the retention. An old frame stored behind a frame that is
/// not yet old stays until that frame has aged too: the run stops at the
/// first removable frame inside the retention and reads nothing behind it.
/// A kept frame holds nothing back.
#[tokio::test]
async fn a_frame_goes_once_it_and_every_removable_frame_stored_before_it_is_old() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        store.append_if_absent(event("old-first", OLD_MS)).await?;
        store.append_if_absent(send("kept-send", RECENT_MS)).await?;
        store.append_if_absent(event("old-second", OLD_MS)).await?;
        store.append_if_absent(event("recent", RECENT_MS)).await?;
        // Stored late with an older time, as a transcript row can be.
        store
            .append_if_absent(frame(
                "old-stored-late",
                "text_complete",
                ConsoleFrameSourceKind::SessionHistory,
                ConsoleFrameStatus::Delivered,
                OLD_MS,
            ))
            .await?;

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.removed, 2);
        assert_eq!(
            keys_beside_the_records(store.as_ref()).await?,
            ["kept-send", "recent", "old-stored-late"],
            "the frame stored behind one that is not yet old stays"
        );

        // One retention after the frame before it was stamped, both are old.
        let run = run_at(&aggregator, RECENT_MS + HOUR_MS + 1).await?;
        assert_eq!(run.removed, 2);
        assert_eq!(
            keys_beside_the_records(store.as_ref()).await?,
            ["kept-send"]
        );
    }
    Ok(())
}

/// A frame stamped later than the run's time is stepped over, and the next
/// run looks at it again: it does not hold the frames stored behind it,
/// and it goes once it is old. This is no guard on the host's clock: the
/// retention reads that clock, and a clock that jumps moves what a run
/// takes for old.
#[tokio::test]
async fn a_frame_stamped_later_than_now_is_stepped_over_and_looked_at_again() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        let ahead = NOW_MS + 10 * HOUR_MS;
        store.append_if_absent(event("old-first", OLD_MS)).await?;
        store.append_if_absent(event("ahead", ahead)).await?;
        store.append_if_absent(event("old-second", OLD_MS)).await?;
        store.append_if_absent(event("recent", RECENT_MS)).await?;

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.removed, 2, "the old frames on both sides of it go");
        assert_eq!(
            keys_beside_the_records(store.as_ref()).await?,
            ["ahead", "recent"]
        );

        // Once its own time is older than the retention it goes like any
        // other frame, and so does what was stored behind it.
        let run = run_at(&aggregator, ahead + HOUR_MS + 1).await?;
        assert_eq!(run.removed, 2);
        assert!(
            keys_beside_the_records(store.as_ref()).await?.is_empty(),
            "only the records of the two runs are left"
        );
    }
    Ok(())
}

/// A run that stepped over a frame stamped later than its time holds the
/// cursor its record names before that frame, through every later step: the
/// steps walk on past it, and the next run begins before it. The run ends
/// however many kept frames lie behind the frame it stepped over.
#[tokio::test]
async fn a_run_that_stepped_over_a_later_frame_holds_its_cursor_before_it() -> TestResult {
    for store in both_stores()? {
        let first = store.append_if_absent(event("old-first", OLD_MS)).await?;
        let ahead = store
            .append_if_absent(event("ahead", NOW_MS + 10 * HOUR_MS))
            .await?;
        // More kept frames than one step of this run walks.
        for index in 0..40 {
            store
                .append_if_absent(send(&format!("kept-{index}"), OLD_MS))
                .await?;
        }
        let last = store.append_if_absent(event("old-last", OLD_MS)).await?;
        let held_at = first.frame.cursor;

        let mut prune = removal(1, "held");
        let mut removed = 0;
        let mut steps = 0;
        let done = loop {
            let done = step(store.as_ref(), &prune).await?;
            removed += done.removed;
            steps += 1;
            assert!(steps <= 10, "the run ends: {done:?}");
            if steps > 1 || done.held {
                assert!(done.held, "a later step holds what an earlier one held");
                assert_eq!(
                    done.walked_through.as_ref(),
                    Some(&held_at),
                    "the cursor stays before the frame that was stepped over"
                );
            }
            if !done.more {
                break done;
            }
            prune = prune.following(&done);
        };
        assert_eq!(removed, 2, "the old frames on both sides go");
        assert!(
            steps > 1,
            "the kept frames behind it took more than one step"
        );
        assert!(
            done.walked_to.as_ref().and_then(ConsoleCursor::seq) >= last.frame.cursor.seq(),
            "the steps walked on to the end of the log: {done:?}"
        );
        let after = stored(store.as_ref()).await?;
        let found = records(&after);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].payload["walked_through"], json!(held_at));
        assert_eq!(found[0].payload["removed"], json!(2));

        // The next run walks on after that cursor and meets the frame again.
        let later = NOW_MS + 12 * HOUR_MS;
        let again = step(
            store.as_ref(),
            &ConsoleLogPrune::removal(
                later - HOUR_MS,
                later,
                10,
                ConsoleLogPruneMarker::new(format!("{RECORD_KEY}later"), RUNTIME, later, HOUR_MS),
            )
            .after(Some(held_at)),
        )
        .await?;
        assert_eq!(again.removed, 1);
        assert!(
            !keys(&stored(store.as_ref()).await?).contains(&ahead.frame.dedupe_key),
            "the frame that was stepped over went once it was old"
        );
    }
    Ok(())
}

/// A run leaves one record in the log: a frame of the console's own
/// identity that says how many frames of which kind went, up to which time
/// and after which cursor the next run walks on. A run that removes nothing
/// leaves none.
#[tokio::test]
async fn a_run_leaves_one_record_of_what_it_removed() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        let seeded = seed(store.as_ref()).await?;
        let before = stored(store.as_ref()).await?;
        let last_walked = before
            .iter()
            .rfind(|frame| seeded.old_kept.contains(&frame.dedupe_key))
            .map(|frame| frame.cursor.clone())
            .ok_or("the kept frames are stored")?;

        let run = run_at(&aggregator, NOW_MS).await?;
        let after = stored(store.as_ref()).await?;
        let found = records(&after);
        assert_eq!(found.len(), 1, "one record for the run");
        let record = found[0];
        assert_eq!(run.marker.as_ref(), Some(record));
        assert_eq!(
            record.identity,
            crate::console_contracts::CONSOLE_GAP_IDENTITY
        );
        assert_eq!(record.mob_id, None, "a record of the default mob");
        assert_eq!(record.source.kind, ConsoleFrameSourceKind::Synthetic);
        assert_eq!(record.timestamp_ms, NOW_MS);
        assert_eq!(record.payload["removed"], json!(seeded.old_removable.len()));
        assert_eq!(record.payload["through_ms"], json!(NOW_MS - HOUR_MS));
        assert_eq!(record.payload["retention_ms"], json!(HOUR_MS));
        assert_eq!(record.payload["more"], json!(false));
        assert_eq!(
            record.payload["walked_through"],
            json!(last_walked),
            "the walk ended at the last frame before the first that is not yet old"
        );
        let mut by_kind = BTreeMap::<String, u64>::new();
        for (kind, _) in removable_kinds() {
            *by_kind.entry(kind.to_string()).or_default() += 1;
        }
        assert_eq!(record.payload["removed_by_kind"], json!(by_kind));
        assert_eq!(run.removed_by_kind, by_kind);

        // Nothing older than the retention is left at the old end: the next
        // run removes nothing and leaves no record of its own.
        let again = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(again.removed, 0);
        assert_eq!(again.marker, None);
        assert_eq!(records(&stored(store.as_ref()).await?).len(), 1);
    }
    Ok(())
}

/// A step removes no more than its limit and says that more remains, so a
/// first run over a long log never holds the log for longer than one step.
/// Each step walks on after the cursor the step before it ended at, and the
/// steps of one run write into one record.
#[tokio::test]
async fn a_run_is_taken_in_bounded_steps_that_share_one_record() -> TestResult {
    for store in both_stores()? {
        let mut cursors = Vec::new();
        for index in 0..25 {
            let stored = store
                .append_if_absent(event(&format!("old-{index}"), OLD_MS))
                .await?;
            cursors.push(stored.frame.cursor);
        }
        let prune = removal(10, "one-run");

        let first = step(store.as_ref(), &prune).await?;
        assert_eq!((first.removed, first.more), (10, true));
        assert_eq!(first.walked_to.as_ref(), Some(&cursors[9]));
        assert_eq!(first.walked_through.as_ref(), Some(&cursors[9]));
        let prune = prune.following(&first);
        let second = step(store.as_ref(), &prune).await?;
        assert_eq!((second.removed, second.more), (10, true));
        assert_eq!(second.walked_to.as_ref(), Some(&cursors[19]));
        let prune = prune.following(&second);
        let third = step(store.as_ref(), &prune).await?;
        assert_eq!((third.removed, third.more), (5, false));
        assert!(!third.held);

        let after = stored(store.as_ref()).await?;
        let found = records(&after);
        assert_eq!(found.len(), 1, "the steps of one run share one record");
        assert_eq!(found[0].payload["removed"], json!(25));
        assert_eq!(found[0].payload["more"], json!(false));
        assert_eq!(third.marker.as_ref(), Some(found[0]));
        assert_eq!(after.len(), 1, "only the record is left");
        // The record is a frame the walk keeps: the last step walked over
        // it, the newest frame of the log, and the next run walks on after
        // it.
        assert!(
            found[0]
                .cursor
                .seq()
                .is_some_and(|seq| Some(seq) > cursors[24].seq())
        );
        assert_eq!(third.walked_through.as_ref(), Some(&found[0].cursor));
        assert_eq!(found[0].payload["walked_through"], json!(found[0].cursor));
    }
    Ok(())
}

/// A census step removes nothing and counts what a removal would take.
#[tokio::test]
async fn a_census_step_counts_and_removes_nothing() -> TestResult {
    for store in both_stores()? {
        let seeded = seed(store.as_ref()).await?;
        let before = stored(store.as_ref()).await?;

        let census = step(
            store.as_ref(),
            &ConsoleLogPrune::census(NOW_MS - HOUR_MS, NOW_MS, 1_000),
        )
        .await?;
        assert_eq!(census.removed, seeded.old_removable.len() as u64);
        assert_eq!(census.marker, None);
        assert!(!census.more);
        assert_eq!(stored(store.as_ref()).await?, before);
    }
    Ok(())
}

/// A cursor a run removed is never given to a later frame, and a reader
/// that holds it reads on from the next frame the log keeps: the log's own
/// read, and the console's, which refuses a cursor past the log's newest.
#[tokio::test]
async fn a_removed_cursor_is_not_given_out_again_and_a_reader_past_it_reads_on() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        let mut cursors = Vec::new();
        for index in 0..5 {
            let outcome = store
                .append_if_absent(event(&format!("old-{index}"), OLD_MS))
                .await?;
            cursors.push(outcome.frame.cursor);
        }
        let highest = cursors
            .iter()
            .filter_map(ConsoleCursor::seq)
            .max()
            .ok_or("the frames have cursors")?;

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.removed, 5);

        // The reader holds the newest cursor the log had given out, and the
        // run removed the frame under it.
        let read = aggregator
            .query_timeline_windowed(ConsoleTimelineWindowQuery {
                identity: Some(IDENTITY.to_string()),
                after: Some(cursors[4].clone()),
                ..Default::default()
            })
            .await;
        assert!(
            read.as_ref().is_ok_and(|page| page.frames.is_empty()),
            "the console answers the reader, with nothing new: {read:?}"
        );

        let later = store.append_if_absent(event("later", NOW_MS)).await?;
        assert!(
            later.frame.cursor.seq().is_some_and(|seq| seq > highest),
            "a later frame is stored past every cursor the log gave out"
        );
        let page = store
            .query_frames(ConsoleTimelineQuery {
                identity: Some(IDENTITY.to_string()),
                mob_id: None,
                conversation_id: None,
                after: Some(cursors[1].clone()),
                limit: 100,
            })
            .await?;
        assert_eq!(keys(&page.frames), vec!["later".to_string()]);
    }
    Ok(())
}

/// A console log store over another that forwards what a run needs and
/// writes down where each step was told to walk on from. With `removes`
/// unset it keeps the provided forms: it cannot remove frames by age. A
/// store told how long a step takes ([`Self::taking`]) waits that long, on
/// the runtime's clock, before each step. It says when a step has returned
/// ([`Self::stepped`]). A store told so ([`Self::never_answering_a_clear`])
/// empties the log at a clear and never answers. A store told so
/// ([`Self::holding_the_newest_cursor`]) says when the log's newest cursor is
/// first asked for and holds the answer until it is told to give it.
struct WatchedStore {
    inner: Arc<dyn ConsoleLogStore>,
    removes: bool,
    each_step: Option<Duration>,
    clear_never_answers: bool,
    holds_the_newest_cursor: std::sync::atomic::AtomicBool,
    newest_cursor_asked: tokio::sync::Notify,
    newest_cursor_answer: tokio::sync::Notify,
    walked_on_after: std::sync::Mutex<Vec<Option<ConsoleCursor>>>,
    stepped: tokio::sync::Notify,
}

impl WatchedStore {
    fn new(removes: bool) -> Self {
        Self {
            removes,
            ..Self::over(Arc::new(InMemoryConsoleLogStore::new()))
        }
    }

    /// The watch over `inner`, a store that removes frames by age.
    fn over(inner: Arc<dyn ConsoleLogStore>) -> Self {
        Self {
            inner,
            removes: true,
            each_step: None,
            clear_never_answers: false,
            holds_the_newest_cursor: std::sync::atomic::AtomicBool::new(false),
            newest_cursor_asked: tokio::sync::Notify::new(),
            newest_cursor_answer: tokio::sync::Notify::new(),
            walked_on_after: std::sync::Mutex::new(Vec::new()),
            stepped: tokio::sync::Notify::new(),
        }
    }

    /// The same store, with each step taking `each_step`.
    fn taking(self, each_step: Duration) -> Self {
        Self {
            each_step: Some(each_step),
            ..self
        }
    }

    /// The same store, whose clear empties the log and never answers.
    fn never_answering_a_clear(self) -> Self {
        Self {
            clear_never_answers: true,
            ..self
        }
    }

    /// The same store, which holds its first answer of the log's newest
    /// cursor ([`Self::newest_cursor_asked`]) until it is told to give it
    /// ([`Self::answer_the_newest_cursor`]).
    fn holding_the_newest_cursor(self) -> Self {
        Self {
            holds_the_newest_cursor: std::sync::atomic::AtomicBool::new(true),
            ..self
        }
    }

    /// Ends once the log's newest cursor was asked for and is held.
    async fn newest_cursor_asked(&self) {
        self.newest_cursor_asked.notified().await;
    }

    /// Lets the held answer of the log's newest cursor go.
    fn answer_the_newest_cursor(&self) {
        self.newest_cursor_answer.notify_one();
    }

    fn walked_on_after(&self) -> Vec<Option<ConsoleCursor>> {
        self.walked_on_after
            .lock()
            .expect("the list of steps")
            .clone()
    }

    /// Ends once a step has returned since this was last awaited.
    async fn stepped(&self) {
        self.stepped.notified().await;
    }
}

#[async_trait::async_trait]
impl ConsoleLogStore for WatchedStore {
    async fn append_if_absent(&self, frame: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.inner.append_if_absent(frame).await
    }

    async fn update_frame_status(
        &self,
        frame_id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.update_frame_status(frame_id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        self.inner.query_frames(query).await
    }

    async fn query_windowed_frames(
        &self,
        query: ConsoleTimelineWindowQuery,
    ) -> ConsoleLogResult<ConsoleTimelineWindowPage> {
        self.inner.query_windowed_frames(query).await
    }

    async fn frame_by_dedupe_key(
        &self,
        dedupe_key: &str,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.frame_by_dedupe_key(dedupe_key).await
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        if self
            .holds_the_newest_cursor
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.newest_cursor_asked.notify_one();
            self.newest_cursor_answer.notified().await;
        }
        self.inner.latest_cursor().await
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        let cleared = self.inner.clear_frames().await;
        if self.clear_never_answers {
            std::future::pending::<()>().await;
        }
        cleared
    }

    async fn record_source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
        source_cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.inner
            .record_source_watermark(runtime_key, source_kind, source_cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        self.inner.source_watermark(runtime_key, source_kind).await
    }

    fn supports_removal_by_age(&self) -> bool {
        self.removes
    }

    async fn remove_frames_older_than(
        &self,
        prune: &ConsoleLogPrune,
    ) -> ConsoleLogResult<ConsoleLogPruned> {
        if !self.removes {
            return Err("this console log store does not remove frames by age".into());
        }
        self.walked_on_after
            .lock()
            .expect("the list of steps")
            .push(prune.after.clone());
        if let Some(each_step) = self.each_step {
            tokio::time::sleep(each_step).await;
        }
        let done = self.inner.remove_frames_older_than(prune).await;
        self.stepped.notify_one();
        done
    }
}

/// A retention declared over a log store that cannot remove frames by age
/// is refused, and the console holds no retention: a host never runs with
/// a retention that removes nothing.
#[tokio::test]
async fn a_store_that_cannot_remove_frames_by_age_refuses_the_declaration() -> TestResult {
    let store = Arc::new(WatchedStore::new(false));
    assert!(!store.supports_removal_by_age());
    assert!(
        store
            .remove_frames_older_than(&ConsoleLogPrune::census(NOW_MS, NOW_MS, 1))
            .await
            .is_err(),
        "the store refuses the removal"
    );
    let aggregator = MetaConsoleAggregator::new(store);

    let refused = aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove);
    assert!(refused.is_err(), "the declaration is refused: {refused:?}");
    assert_eq!(aggregator.log_retention(), None);
    assert_eq!(aggregator.run_log_retention(NOW_MS).await?, None);
    Ok(())
}

/// A console declares its retention once: the same declaration again is
/// taken, and another is refused and changes nothing.
#[tokio::test]
async fn a_second_declaration_that_differs_is_refused() -> TestResult {
    let store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
    let aggregator = removing(&store)?;
    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove)?;

    let longer = ConsoleLogRetention::from_millis(2 * HOUR_MS)?;
    let refused = aggregator.declare_log_retention(longer, ConsoleLogRetentionMode::Remove);
    assert!(
        refused.is_err(),
        "another retention is refused: {refused:?}"
    );
    let refused = aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::CensusOnly);
    assert!(refused.is_err(), "another mode is refused: {refused:?}");
    assert_eq!(aggregator.log_retention(), Some(hour()));
    Ok(())
}

/// A start walks on from the cursor the newest record holds: a console
/// started over a log an earlier one ran over does not walk the old end's
/// kept frames again. A log that holds no record, or whose record names a
/// cursor past its newest frame (a log that was replaced), is walked from
/// the old end.
#[tokio::test]
async fn a_start_walks_on_from_the_cursor_the_newest_record_holds() -> TestResult {
    let watched = Arc::new(WatchedStore::new(true));
    let store: Arc<dyn ConsoleLogStore> = watched.clone();
    seed(store.as_ref()).await?;

    // The first console finds no record: it walks from the old end.
    let first = removing(&store)?;
    let run = run_at(&first, NOW_MS).await?;
    let reached: ConsoleCursor = serde_json::from_value(
        run.marker
            .as_ref()
            .ok_or("the run removed frames and left its record")?
            .payload["walked_through"]
            .clone(),
    )?;
    assert_eq!(watched.walked_on_after(), vec![None]);

    // A console started afterwards holds nothing of the first one's: it
    // reads the record and walks on after its cursor.
    let second = removing(&store)?;
    run_at(&second, NOW_MS).await?;
    assert_eq!(
        watched.walked_on_after(),
        vec![None, Some(reached.clone())],
        "the second console's walk begins where the record says the first one's ended"
    );

    // A record whose cursor lies past the log's newest frame says nothing
    // about this log. It names this release's rule, so nothing but its
    // cursor sets it aside.
    store.clear_frames().await?;
    store
        .append_if_absent(NewConsoleFrame {
            identity: crate::console_contracts::CONSOLE_GAP_IDENTITY.to_string(),
            conversation_id: None,
            payload: json!({ "walked_through": reached, "keep_rule": 2 }),
            ..frame(
                "console-log-pruned:of-another-log",
                CONSOLE_LOG_PRUNED_FRAME_KIND,
                ConsoleFrameSourceKind::Synthetic,
                ConsoleFrameStatus::Completed,
                OLD_MS,
            )
        })
        .await?;
    let third = removing(&store)?;
    run_at(&third, NOW_MS).await?;
    assert_eq!(
        watched.walked_on_after().last(),
        Some(&None),
        "a cursor past the log's newest frame is not walked on from"
    );
    Ok(())
}

/// A record names the rule its run's walk went by. This release names a
/// kind as removable that the rule before it kept (the records of a
/// member's kickoff), so a walk by that rule stepped over every frame of the
/// kind it met, and those frames lie before the cursor its record holds. A
/// start does not walk on from such a record: it walks the old end again.
#[tokio::test]
async fn a_record_of_the_rule_before_this_one_is_not_walked_on_from() -> TestResult {
    let watched = Arc::new(WatchedStore::new(true));
    let store: Arc<dyn ConsoleLogStore> = watched.clone();
    seed(store.as_ref()).await?;
    let newest = store
        .latest_cursor()
        .await?
        .ok_or("the seeded log holds frames")?;
    // The record of a run by the rule before this one: its cursor names a
    // frame this log holds, so nothing but the rule it names sets it aside.
    store
        .append_if_absent(NewConsoleFrame {
            identity: crate::console_contracts::CONSOLE_GAP_IDENTITY.to_string(),
            conversation_id: None,
            payload: json!({ "walked_through": newest, "keep_rule": 1 }),
            ..frame(
                "console-log-pruned:by-the-rule-before",
                CONSOLE_LOG_PRUNED_FRAME_KIND,
                ConsoleFrameSourceKind::Synthetic,
                ConsoleFrameStatus::Completed,
                OLD_MS,
            )
        })
        .await?;

    let console = removing(&store)?;
    run_at(&console, NOW_MS).await?;
    assert_eq!(
        watched.walked_on_after().first(),
        Some(&None),
        "the walk begins at the old end, not after the cursor of a record by the rule before"
    );
    Ok(())
}

/// A retention below one hour is refused where it is made.
#[test]
fn a_retention_below_one_hour_is_refused() {
    assert_eq!(
        ConsoleLogRetention::from_millis(ConsoleLogRetention::MIN_RETENTION_MS - 1),
        Err(ConsoleLogRetentionError::BelowMinimum {
            retention_ms: ConsoleLogRetention::MIN_RETENTION_MS - 1,
            minimum_ms: ConsoleLogRetention::MIN_RETENTION_MS,
        })
    );
    assert_eq!(hour().retention_ms(), HOUR_MS);
    assert_eq!(hour().cutoff_ms(NOW_MS), NOW_MS - HOUR_MS);
}

/// Every table of the log at `path`, row by row.
fn dump_every_table(path: &Path) -> BTreeMap<String, Vec<Vec<rusqlite::types::Value>>> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the log read-only");
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .expect("list the tables")
        .query_map([], |row| row.get(0))
        .expect("read the tables")
        .collect::<Result<_, _>>()
        .expect("table names");
    tables
        .into_iter()
        .map(|table| {
            let mut statement = conn
                .prepare(&format!("SELECT * FROM \"{table}\" ORDER BY rowid"))
                .expect("read a table");
            let columns = statement.column_count();
            let rows = statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|column| row.get::<_, rusqlite::types::Value>(column))
                        .collect::<Result<Vec<_>, _>>()
                })
                .expect("read the rows")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows");
            (table, rows)
        })
        .collect()
}

/// A candidate launch removes nothing: its run counts what the
/// authoritative launch will remove, and every table of the log is row for
/// row what it was.
#[tokio::test]
async fn a_candidate_launch_removes_nothing_and_counts_what_will_go() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("console-log-under-test.sqlite3");
    let store: Arc<dyn ConsoleLogStore> = Arc::new(SqliteConsoleLogStore::open(&path)?);
    let seeded = seed(store.as_ref()).await?;
    store
        .record_source_watermark(RUNTIME, ConsoleFrameSourceKind::ConsoleEvent, "event-7")
        .await?;
    let aggregator = MetaConsoleAggregator::new(store.clone());
    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::CensusOnly)?;
    let before = dump_every_table(&path);
    assert!(
        before.get("console_frames").is_some_and(|rows| rows.len()
            == seeded.old_removable.len() + seeded.old_kept.len() + seeded.recent.len()),
        "the dump reads the frames: {:?}",
        before.keys().collect::<Vec<_>>()
    );

    let run = run_at(&aggregator, NOW_MS).await?;

    assert_eq!(run.removed, 0);
    assert_eq!(run.marker, None);
    assert_eq!(run.would_remove, Some(seeded.old_removable.len() as u64));
    assert!(
        !run.would_remove_more,
        "the one step reached the end of what is old"
    );
    assert_eq!(dump_every_table(&path), before);
    Ok(())
}

fn rfc3339(timestamp_ms: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(timestamp_ms as i64)
        .expect("a time in range")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn assistant_message(id: &str, text: &str, created_at_ms: u64) -> Value {
    json!({
        "role": "block_assistant",
        "blocks": [{ "block_type": "text", "data": { "text": text } }],
        "stop_reason": "end_turn",
        "created_at": rfc3339(created_at_ms),
        "assistant_message_id": id,
    })
}

fn history_page(
    session: &str,
    messages: &[Value],
) -> ConsoleLogResult<meerkat_core::service::SessionHistoryPage> {
    let messages = messages
        .iter()
        .cloned()
        .map(serde_json::from_value)
        .collect::<Result<Vec<Message>, _>>()?;
    Ok(meerkat_core::service::SessionHistoryPage::from_messages(
        meerkat_core::types::SessionId::parse(session)?,
        &messages,
        meerkat_core::service::SessionHistoryQuery::default(),
    ))
}

/// The transcript rows the log holds for `identity`, by their text, sorted.
async fn transcript_texts(
    store: &dyn ConsoleLogStore,
    identity: &str,
) -> ConsoleLogResult<Vec<String>> {
    let page = store
        .query_frames(ConsoleTimelineQuery {
            identity: Some(identity.to_string()),
            mob_id: None,
            conversation_id: None,
            after: None,
            limit: 1_000,
        })
        .await?;
    let mut texts: Vec<String> = page
        .frames
        .iter()
        .filter(|frame| {
            frame.source.kind == ConsoleFrameSourceKind::SessionHistory
                && frame.kind == "text_complete"
        })
        .filter_map(|frame| frame.payload["text"].as_str().map(str::to_string))
        .collect();
    texts.sort();
    Ok(texts)
}

const OLD_MESSAGE: &str = "00000000-0000-4000-8000-000000000a01";
const RECENT_MESSAGE: &str = "00000000-0000-4000-8000-000000000a02";
const LATER_MESSAGE: &str = "00000000-0000-4000-8000-000000000a03";
const OLD_ANSWER: &str = "1 An answer older than the retention";
const RECENT_ANSWER: &str = "2 An answer inside the retention";
const LATER_ANSWER: &str = "3 A later answer";

/// A live session of a stress runtime's one member, seated idle, with what
/// a history pass over it needs. The runtime is registered with a console
/// directly, so no discovery loop runs and only a row starts a pass.
struct LiveSession {
    _temp: tempfile::TempDir,
    runtime: Arc<crate::unified_runtime::UnifiedRuntime>,
    durable: Arc<dyn meerkat_runtime::RuntimeStore>,
    service: super::tests::DelayedHistorySessionService,
    entry: RuntimeEntry,
    record: ConsoleIdentityRecord,
    session_id: String,
}

impl LiveSession {
    async fn start() -> Result<Self, Failure> {
        let durable: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let (temp, runtime, service) =
            super::tests::build_stress_runtime_with_durable_runtime_store(
                0,
                Duration::ZERO,
                Some(durable.clone()),
            )
            .await;
        runtime
            .spawn(meerkat_mob::SpawnMemberSpec::from_wire(
                "worker".to_string(),
                "agent-0".to_string(),
                None,
                None,
                None,
            ))
            .await?;
        let mut entry = super::tests::runtime_entry_for_test(RUNTIME, &runtime);
        entry.identity_namespace.clear();
        let member = runtime
            .mob_handle()
            .list_members_observation_snapshot()
            .await
            .into_iter()
            .next()
            .ok_or("fixture member missing")?;
        let record = identity_record_for_member(&entry, &runtime.mob_handle(), &member)
            .await
            .ok_or("fixture identity missing")?;
        let session_id = record.session_id.clone().ok_or("fixture session missing")?;
        super::tests::commit_fixture_session_boundary(durable.as_ref(), &session_id, "committed")
            .await;
        Ok(Self {
            _temp: temp,
            runtime,
            durable,
            service,
            entry,
            record,
            session_id,
        })
    }

    /// The session commits: its committed boundary moves, as it does when a
    /// session's transcript changes. A pass over a session nothing was
    /// committed to since the last complete pass read it reads no
    /// transcript, so a row whose transcript changes says so first.
    async fn commits(&self, note: &str) {
        super::tests::commit_fixture_session_boundary(
            self.durable.as_ref(),
            &self.session_id,
            note,
        )
        .await;
    }

    /// Register the session's runtime with `aggregator`, as a start does.
    fn register_with(&self, aggregator: &MetaConsoleAggregator) -> ConsoleLogResult<()> {
        aggregator
            .inner
            .runtimes
            .write()
            .map_err(|_| std::io::Error::other("runtime fixture lock"))?
            .insert(RUNTIME.into(), self.entry.clone());
        Ok(())
    }

    /// One forced history pass of `aggregator` over a transcript of
    /// `messages`, with the member read as settled. A pass that ends
    /// without reading the transcript leaves the read scripted for it
    /// behind, so what an earlier pass left is dropped first.
    async fn pass(&self, aggregator: &MetaConsoleAggregator, messages: &[Value]) -> TestResult {
        self.service.forget_scripted_history();
        self.service
            .script_history([super::tests::ScriptedHistoryRead {
                page: Some(history_page(&self.session_id, messages)?),
                gate: None,
            }]);
        backfill_one_session_history_with_refresh_observer(
            aggregator.inner.clone(),
            SessionBackfillTarget {
                assistant_refresh:
                    assistant_history_refresh::AssistantHistoryRefreshReason::Recovery,
                provenance: None,
                entry: self.entry.clone(),
                record: self.record.clone(),
                session_id: self.session_id.clone(),
            },
            true,
            |_, _, _, _| {
                Box::pin(std::future::ready(
                    assistant_history_refresh::AssistantHistoryRefreshGate::Settled,
                ))
            },
        )
        .await?;
        Ok(())
    }

    async fn stop(self) -> TestResult {
        self.runtime.mob_handle().stop().await?;
        Ok(())
    }
}

/// A live session with transcript rows older than the cutoff is pruned, a
/// further history pass runs, and none of the removed rows is stored again:
/// not by the console that removed them, and not by a console started over
/// the same log afterwards, which holds nothing of what the first one read.
/// The cutoff is the declaration's: a console over the same log that
/// declares no retention stores the whole transcript again.
#[tokio::test]
async fn a_transcript_row_a_run_removed_is_not_stored_again_by_a_later_history_pass() -> TestResult
{
    let session = LiveSession::start().await?;
    let store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
    let aggregator = MetaConsoleAggregator::new(store.clone());
    session.register_with(&aggregator)?;
    // The run below is told a time two hours after the passes, so that
    // every frame the first pass stores at the head of the log is old by
    // then. The second message is stamped inside the retention at that time.
    let now = current_time_ms();
    let run_time = now + 2 * HOUR_MS;
    let old = assistant_message(OLD_MESSAGE, OLD_ANSWER, now - 3 * HOUR_MS);
    let recent = assistant_message(RECENT_MESSAGE, RECENT_ANSWER, run_time - HOUR_MS / 2);
    let transcript = [old, recent];

    // No retention is declared yet: the pass stores the whole transcript.
    session.pass(&aggregator, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [OLD_ANSWER, RECENT_ANSWER],
        "a log that declares no retention holds the whole transcript"
    );

    // The host declares a retention, and a run removes the old row.
    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove)?;
    let run = run_at(&aggregator, run_time).await?;
    assert!(run.removed > 0, "the run removed the old row: {run:?}");
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER]
    );

    // A further pass of the same console over the same transcript.
    session.pass(&aggregator, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER],
        "the console that removed the row does not store it again"
    );

    // A console started over the same log, with the same declaration.
    let restarted = removing(&store)?;
    session.register_with(&restarted)?;
    session.pass(&restarted, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER],
        "a console started afterwards does not store it again either"
    );

    // A console started over the same log that declares no retention holds
    // itself to no cutoff: the session still has the message, and the pass
    // stores its row again.
    let undeclared = MetaConsoleAggregator::new(store.clone());
    session.register_with(&undeclared)?;
    session.pass(&undeclared, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [OLD_ANSWER, RECENT_ANSWER],
        "without a declared retention the pass stores the whole transcript"
    );
    session.stop().await
}

/// The session-history pass keeps to the retention's cutoff from the first
/// pass on. The transcript of a live session holds a message older than
/// the retention: a pass stores the messages inside the retention and not
/// the older one, and a later pass over a transcript that grew does not
/// store it either.
#[tokio::test]
async fn a_transcript_row_older_than_the_retention_is_not_stored() -> TestResult {
    let session = LiveSession::start().await?;
    let store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
    let aggregator = removing(&store)?;
    session.register_with(&aggregator)?;
    let now = current_time_ms();
    let old = assistant_message(OLD_MESSAGE, OLD_ANSWER, now - 2 * HOUR_MS);
    let recent = assistant_message(RECENT_MESSAGE, RECENT_ANSWER, now - 60_000);

    session
        .pass(&aggregator, &[old.clone(), recent.clone()])
        .await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER],
        "the pass stores the transcript inside the retention alone"
    );

    // The transcript grew: the session committed, and the pass projects the
    // whole of it again.
    let later = assistant_message(LATER_MESSAGE, LATER_ANSWER, now - 1_000);
    session.commits("a later answer").await;
    session.pass(&aggregator, &[old, recent, later]).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER, LATER_ANSWER],
        "a later pass does not store the older row either"
    );
    session.stop().await
}

const REPLACEMENT_MESSAGE: &str = "00000000-0000-4000-8000-000000000a04";
const REPLACEMENT_ANSWER: &str = "0 A summary in place of the older answers";

/// A retention run that removed frames replaces the log's prefix witness,
/// so a console does not go on from what it read of a member's frames
/// before the run: that reading names the removed row. Its next pass reads
/// the member's frames anew, and the removed row stays out: over the same
/// transcript, over a transcript that grew, and over one the session
/// rewrote at the removed row's place.
#[tokio::test]
async fn a_console_that_read_a_row_before_a_run_removed_it_does_not_store_it_again() -> TestResult {
    let session = LiveSession::start().await?;
    let store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
    let aggregator = MetaConsoleAggregator::new(store.clone());
    session.register_with(&aggregator)?;
    // The run is told a time two hours after the passes before it, and the
    // messages that stay are stamped inside the retention at that time.
    let now = current_time_ms();
    let run_time = now + 2 * HOUR_MS;
    let old = assistant_message(OLD_MESSAGE, OLD_ANSWER, now - 3 * HOUR_MS);
    let recent = assistant_message(RECENT_MESSAGE, RECENT_ANSWER, run_time - HOUR_MS / 2);
    let transcript = [old.clone(), recent.clone()];

    // The first pass stores the rows; the second reads them from the log
    // into what the console keeps of the member's frames.
    session.pass(&aggregator, &transcript).await?;
    session.pass(&aggregator, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [OLD_ANSWER, RECENT_ANSWER]
    );
    let witness = store.history_prefix_revision().await?;

    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove)?;
    let run = run_at(&aggregator, run_time).await?;
    assert!(run.removed > 0, "the run removed the old row: {run:?}");
    assert_ne!(
        store.history_prefix_revision().await?,
        witness,
        "a retention run that removed frames replaces the prefix witness"
    );

    session.pass(&aggregator, &transcript).await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER],
        "the same transcript: the removed row stays out"
    );

    let later = assistant_message(LATER_MESSAGE, LATER_ANSWER, run_time - HOUR_MS / 3);
    session.commits("a later answer").await;
    session
        .pass(&aggregator, &[old, recent, later.clone()])
        .await?;
    assert_eq!(
        transcript_texts(store.as_ref(), &session.record.identity).await?,
        [RECENT_ANSWER, LATER_ANSWER],
        "a transcript that grew: the new row is stored, the removed one stays out"
    );

    // The session rewrites its transcript: another message stands where the
    // two older ones stood.
    let replacement = assistant_message(
        REPLACEMENT_MESSAGE,
        REPLACEMENT_ANSWER,
        run_time - HOUR_MS / 4,
    );
    session.commits("a rewritten transcript").await;
    session.pass(&aggregator, &[replacement, later]).await?;
    let texts = transcript_texts(store.as_ref(), &session.record.identity).await?;
    assert!(
        texts.iter().any(|text| text == REPLACEMENT_ANSWER),
        "the message that took the place is stored: {texts:?}"
    );
    assert!(
        texts.iter().all(|text| text != OLD_ANSWER),
        "the removed row stays out of a rewritten transcript too: {texts:?}"
    );
    session.stop().await
}

/// A console whose timeline was cleared walks its log from the old end
/// again: the cursor its last run kept names no frame of the log that
/// follows. A log may give its cursors out again after a clear (the
/// in-memory one does), so a run that walked on after the kept cursor would
/// look at none of the frames stored since, for as long as the new log is
/// shorter than the old one was.
#[tokio::test]
async fn a_cleared_timeline_is_walked_from_its_old_end_again() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        for index in 0..5 {
            store
                .append_if_absent(event(&format!("old-{index}"), OLD_MS))
                .await?;
        }
        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.removed, 5);

        aggregator.clear_timeline_frames().await?;
        assert!(
            stored(store.as_ref()).await?.is_empty(),
            "the clear took the frames, the run's record among them"
        );
        // Fewer frames than the log held before the clear.
        for index in 0..3 {
            store
                .append_if_absent(event(&format!("after-the-clear-{index}"), OLD_MS))
                .await?;
        }

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(
            run.removed, 3,
            "the frames stored after the clear are walked, and go"
        );
        assert!(
            keys_beside_the_records(store.as_ref()).await?.is_empty(),
            "only the run's record is left"
        );
    }
    Ok(())
}

/// A run that was in flight when the timeline was cleared keeps no cursor:
/// what it walked names no frame of the log that follows, so it leaves the
/// walk's start to the clear and ends. A run that begins after the clear
/// keeps its cursor as before.
#[test]
fn a_run_in_flight_when_the_timeline_is_cleared_keeps_no_cursor() {
    let state = retention::LogRetentionState::default();
    let clears = state.clears();
    assert!(
        state.keep_walk_start(clears, Some(ConsoleCursor::from_seq(7))),
        "a run keeps the cursor it walked through while the log is not cleared"
    );
    assert!(!state.next_walk_begins_at_the_old_end());

    state.log_cleared();
    assert!(
        state.next_walk_begins_at_the_old_end(),
        "a clear sends the next run to the old end"
    );
    assert!(
        !state.keep_walk_start(clears, Some(ConsoleCursor::from_seq(9))),
        "a run that began before the clear is told to end"
    );
    assert!(
        state.next_walk_begins_at_the_old_end(),
        "and the cursor it walked through is not kept"
    );

    assert!(
        state.keep_walk_start(state.clears(), Some(ConsoleCursor::from_seq(3))),
        "a run that begins after the clear keeps its cursor"
    );
    assert!(!state.next_walk_begins_at_the_old_end());
}

/// A run that a clear of the timeline overtakes writes nothing into the log
/// that follows. The run's first step removes a thousand frames and the run
/// pauses; the timeline is cleared, and as many old frames as before are
/// stored again, under the cursors the log gives out again. The run's next
/// step would walk on after a cursor of the log that is gone: it would take
/// the one frame behind it and leave the run's record there, with a cursor
/// that says the frames before it were walked. A console that starts over
/// that log, as a gateway does after a restart, begins where the newest
/// record says, and would never look at those frames. So the run ends
/// before it touches the log again, and the console that starts over it
/// walks from the old end and removes every old frame.
#[tokio::test(start_paused = true)]
async fn a_run_that_a_clear_overtakes_writes_nothing_into_the_log_that_follows() -> TestResult {
    const FRAMES: usize = 1_001;
    for inner in both_stores()? {
        let watched =
            Arc::new(WatchedStore::over(inner.clone()).taking(Duration::from_millis(200)));
        let store: Arc<dyn ConsoleLogStore> = watched.clone();
        // One more old frame than a step removes.
        for index in 0..FRAMES {
            inner
                .append_if_absent(event(&format!("before-the-clear-{index}"), OLD_MS))
                .await?;
        }
        let aggregator = removing(&store)?;

        let (run, overtaken) = tokio::join!(run_at(&aggregator, NOW_MS), async {
            // The first step has returned, and the run pauses for as long
            // as the step took.
            watched.stepped().await;
            aggregator.clear_timeline_frames().await?;
            for index in 0..FRAMES {
                inner
                    .append_if_absent(event(&format!("after-the-clear-{index}"), OLD_MS))
                    .await?;
            }
            Ok::<(), Failure>(())
        });
        overtaken?;
        let run = run?;
        let left = stored(inner.as_ref()).await?;
        let records_left = records(&left).len();
        let stored_since_the_clear = left
            .iter()
            .filter(|frame| frame.dedupe_key.starts_with("after-the-clear-"))
            .count();

        // A console that starts over the same log reads its newest record,
        // as a restarted gateway does.
        let restarted = removing(&inner)?;
        run_at(&restarted, NOW_MS).await?;
        let old_frames_left = keys_beside_the_records(inner.as_ref()).await?;
        assert!(
            old_frames_left.is_empty(),
            "a console that starts over the log removes every old frame stored since the \
             clear; {} are left",
            old_frames_left.len()
        );
        assert_eq!(
            records_left, 0,
            "the run the clear overtook leaves no record in the log that follows"
        );
        assert_eq!(
            stored_since_the_clear, FRAMES,
            "and removed none of the frames stored since the clear"
        );
        assert_eq!(
            run.removed, 1_000,
            "it removed its first step's frames, before the clear, and no more"
        );
    }
    Ok(())
}

/// A clear counts itself before it empties the log, so a clear that is
/// dropped part-way has still ended the run it overtook. Here the store
/// empties the log at the clear and never answers, and the clear is dropped
/// while it waits, as a caller does that stops waiting for it. The log is
/// empty all the same, and old frames are stored again under the cursors it
/// gives out again. The run makes no further step, and the same console's
/// next run walks from the old end and removes every old frame.
#[tokio::test(start_paused = true)]
async fn a_clear_that_is_dropped_part_way_has_still_ended_the_run_it_overtook() -> TestResult {
    const FRAMES: usize = 1_001;
    for inner in both_stores()? {
        let watched = Arc::new(
            WatchedStore::over(inner.clone())
                .taking(Duration::from_millis(200))
                .never_answering_a_clear(),
        );
        let store: Arc<dyn ConsoleLogStore> = watched.clone();
        for index in 0..FRAMES {
            inner
                .append_if_absent(event(&format!("before-the-clear-{index}"), OLD_MS))
                .await?;
        }
        let aggregator = removing(&store)?;

        let (run, overtaken) = tokio::join!(run_at(&aggregator, NOW_MS), async {
            // The first step has returned, and the run pauses for as long
            // as the step took: the clear is dropped well inside that pause.
            watched.stepped().await;
            let dropped = tokio::time::timeout(
                Duration::from_millis(50),
                aggregator.clear_timeline_frames(),
            )
            .await;
            assert!(
                dropped.is_err(),
                "the store never answers the clear, so the clear is dropped"
            );
            assert!(
                stored(inner.as_ref()).await?.is_empty(),
                "the store had emptied the log before the clear was dropped"
            );
            for index in 0..FRAMES {
                inner
                    .append_if_absent(event(&format!("after-the-clear-{index}"), OLD_MS))
                    .await?;
            }
            Ok::<(), Failure>(())
        });
        overtaken?;
        let run = run?;
        let left = stored(inner.as_ref()).await?;
        assert_eq!(
            run.removed, 1_000,
            "the run made no step after the clear began"
        );
        assert_eq!(
            run.marker, None,
            "it answers no record: the one its first step wrote went with the log"
        );
        assert!(
            records(&left).is_empty(),
            "and left no record in the log that follows"
        );
        assert_eq!(left.len(), FRAMES, "nor removed a frame stored since");

        let next = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(
            next.removed, 1_001,
            "the same console's next run walks from the old end"
        );
        assert!(
            keys_beside_the_records(inner.as_ref()).await?.is_empty(),
            "and every old frame stored since the clear goes"
        );
    }
    Ok(())
}

/// The same for a run's first step. A console that starts over a log reads
/// where its newest record says the walk goes on, and then makes its first
/// step. Here the timeline is cleared between the two, and old frames are
/// stored again, past the cursor the record named. The step would walk on
/// after that cursor in the log that follows: it would take the frames
/// behind it and leave a record there. So the run asks the store for no
/// step, and a console that starts over the log afterwards removes every
/// old frame.
#[tokio::test]
async fn a_clear_before_the_first_step_of_a_run_ends_it_before_it_touches_the_log() -> TestResult {
    for inner in both_stores()? {
        // The run of an earlier console leaves its record: the walk goes on
        // after the frames it removed.
        for index in 0..5 {
            inner
                .append_if_absent(event(&format!("before-the-clear-{index}"), OLD_MS))
                .await?;
        }
        let earlier = removing(&inner)?;
        assert_eq!(run_at(&earlier, NOW_MS).await?.removed, 5);

        let watched = Arc::new(WatchedStore::over(inner.clone()).holding_the_newest_cursor());
        let store: Arc<dyn ConsoleLogStore> = watched.clone();
        let aggregator = removing(&store)?;
        let (run, overtaken) = tokio::join!(run_at(&aggregator, NOW_MS), async {
            // The run has read the record and asks how far the log reaches,
            // which is the last thing it reads before its first step.
            watched.newest_cursor_asked().await;
            aggregator.clear_timeline_frames().await?;
            for index in 0..8 {
                inner
                    .append_if_absent(event(&format!("after-the-clear-{index}"), OLD_MS))
                    .await?;
            }
            watched.answer_the_newest_cursor();
            Ok::<(), Failure>(())
        });
        overtaken?;
        let run = run?;
        assert!(
            watched.walked_on_after().is_empty(),
            "the run asked the store for no step"
        );
        assert_eq!(run.removed, 0, "and removed nothing");
        let left = stored(inner.as_ref()).await?;
        assert!(
            records(&left).is_empty(),
            "nor left a record in the log that follows"
        );
        assert_eq!(left.len(), 8, "which holds every frame stored since");

        let restarted = removing(&inner)?;
        run_at(&restarted, NOW_MS).await?;
        assert!(
            keys_beside_the_records(inner.as_ref()).await?.is_empty(),
            "a console that starts over the log removes every old frame stored since the clear"
        );
    }
    Ok(())
}

/// A step over the SQLite log is handed to a blocking thread: while it
/// waits for the log, and while it removes, it holds no thread of the
/// runtime it was called on. Here another connection holds the log's write
/// lock and the step waits for it. The runtime has one thread, and that
/// thread comes back to this row while the step waits, which it could not
/// do if the step waited on it.
#[tokio::test(flavor = "current_thread")]
async fn a_step_over_the_sqlite_log_holds_no_thread_of_the_runtime() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("console-log-under-test.sqlite3");
    let store: Arc<dyn ConsoleLogStore> = Arc::new(SqliteConsoleLogStore::open(&path)?);
    store.append_if_absent(event("old", OLD_MS)).await?;

    let holder = rusqlite::Connection::open(&path)?;
    holder.execute_batch("BEGIN IMMEDIATE")?;
    let waiting = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .remove_frames_older_than(&removal(10, "another-thread"))
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !waiting.is_finished(),
        "the step waits for the log's write lock, and not on the runtime's one thread"
    );
    holder.execute_batch("COMMIT")?;
    let done = waiting.await??;
    assert_eq!(done.removed, 1);
    Ok(())
}

/// A step that removes frames replaces the log's prefix witness, so a
/// console that kept a reading of a member's frames reads them anew. A
/// census replaces nothing, and neither does a step that finds nothing to
/// remove.
#[tokio::test]
async fn a_step_that_removes_replaces_the_prefix_witness_and_no_other_step_does() -> TestResult {
    for store in both_stores()? {
        store.append_if_absent(event("old", OLD_MS)).await?;
        store.append_if_absent(event("recent", RECENT_MS)).await?;
        let witness = store.history_prefix_revision().await?;
        assert!(witness.is_some(), "both bundled stores keep a witness");

        let census = step(
            store.as_ref(),
            &ConsoleLogPrune::census(NOW_MS - HOUR_MS, NOW_MS, 10),
        )
        .await?;
        assert_eq!(census.removed, 1);
        assert_eq!(
            store.history_prefix_revision().await?,
            witness,
            "a census replaces nothing"
        );

        let removed = step(store.as_ref(), &removal(10, "witness")).await?;
        assert_eq!(removed.removed, 1);
        let replaced = store.history_prefix_revision().await?;
        assert_ne!(
            replaced, witness,
            "a step that removed a frame replaces the witness"
        );

        let nothing = step(store.as_ref(), &removal(10, "witness-again")).await?;
        assert_eq!(nothing.removed, 0);
        assert_eq!(
            store.history_prefix_revision().await?,
            replaced,
            "a step that removes nothing leaves the witness"
        );
    }
    Ok(())
}

/// The snapshot frames the session-history pass wrote for `identity`: each
/// kind with the key of its newest frame.
async fn history_snapshots(
    store: &dyn ConsoleLogStore,
    identity: &str,
) -> ConsoleLogResult<BTreeMap<String, String>> {
    let page = store
        .query_frames(ConsoleTimelineQuery {
            identity: Some(identity.to_string()),
            mob_id: None,
            conversation_id: None,
            after: None,
            limit: 1_000,
        })
        .await?;
    Ok(page
        .frames
        .into_iter()
        .filter(|frame| {
            frame.source.kind == ConsoleFrameSourceKind::SessionHistory
                && frame.kind.ends_with("_snapshot")
        })
        .map(|frame| (frame.kind, frame.dedupe_key))
        .collect())
}

/// A run removes the snapshot frames a session's history pass wrote once
/// they are old. The next pass of that session writes the current ones
/// again, in the same process: the run replaced the log's prefix witness,
/// so the pass drops what it kept of the member's frames (the last
/// snapshot of each kind among it) and reads them from the log anew. A
/// pass that went on from its earlier reading would find its last snapshot
/// equal to the current one and write nothing, and the log would hold no
/// snapshot of the session until the gateway started again. No row the run
/// removed comes back with the snapshots.
#[tokio::test]
async fn a_pass_after_a_run_writes_the_snapshots_the_run_removed_again() -> TestResult {
    let session = LiveSession::start().await?;
    let store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
    let aggregator = MetaConsoleAggregator::new(store.clone());
    session.register_with(&aggregator)?;
    let identity = session.record.identity.clone();
    // The run is told a time two hours after the passes before it. The
    // snapshots are stamped at their pass, so they are old by then; the
    // second message is stamped inside the retention at that time, and its
    // row is stored behind them.
    let now = current_time_ms();
    let run_time = now + 2 * HOUR_MS;
    let old = assistant_message(OLD_MESSAGE, OLD_ANSWER, now - 3 * HOUR_MS);
    let recent = assistant_message(RECENT_MESSAGE, RECENT_ANSWER, run_time - HOUR_MS / 2);
    let transcript = [old, recent];

    // The first pass stores the snapshots and the rows; the second reads
    // them from the log into what the console keeps of the member's frames.
    session.pass(&aggregator, &transcript).await?;
    session.pass(&aggregator, &transcript).await?;
    let written = history_snapshots(store.as_ref(), &identity).await?;
    assert!(
        written.contains_key("assistant_history_snapshot"),
        "the first pass wrote the session's snapshot: {written:?}"
    );

    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::Remove)?;
    let run = run_at(&aggregator, run_time).await?;
    assert!(run.removed > 0, "the run removed frames: {run:?}");
    assert!(
        history_snapshots(store.as_ref(), &identity)
            .await?
            .is_empty(),
        "the run removed the snapshots"
    );
    assert_eq!(
        transcript_texts(store.as_ref(), &identity).await?,
        [RECENT_ANSWER],
        "and left the row that is not yet old"
    );

    session.pass(&aggregator, &transcript).await?;
    let current = history_snapshots(store.as_ref(), &identity).await?;
    assert_eq!(
        current.keys().collect::<Vec<_>>(),
        written.keys().collect::<Vec<_>>(),
        "the pass after the run writes the session's current snapshots again"
    );
    assert_eq!(
        transcript_texts(store.as_ref(), &identity).await?,
        [RECENT_ANSWER],
        "and no row the run removed"
    );
    // What the console keeps of the member's frames names no frame the run
    // removed.
    let kept = aggregator
        .inner
        .notice_observations
        .lock()
        .expect("what the console keeps of its members' frames")
        .entries
        .get(&(
            RUNTIME.to_string(),
            identity.clone(),
            session.session_id.clone(),
        ))
        .cloned()
        .ok_or("the pass kept its reading of the member's frames")?;
    for (kind, snapshot) in [
        (
            "assistant_history_snapshot",
            &kept.previous_assistant_snapshot,
        ),
        ("runtime_notice_snapshot", &kept.previous_snapshot),
    ] {
        if let (Some(removed), Some(snapshot)) = (written.get(kind), snapshot) {
            assert_ne!(
                &snapshot.dedupe_key, removed,
                "the console no longer holds the removed {kind} as its last one"
            );
        }
    }
    session.stop().await
}

/// A frame of a kind this release does not name as removable stays,
/// however old it is, and holds nothing back: it is stepped over, and the
/// old removable frames stored behind it go. A later release may write a
/// frame it wants kept, and a gateway of this release that is started over
/// its log, with the retention still declared, removes none of them.
#[tokio::test]
async fn a_frame_of_a_kind_this_release_does_not_name_stays_and_holds_nothing_back() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        store.append_if_absent(event("old-first", OLD_MS)).await?;
        let of_the_live_stream = store
            .append_if_absent(frame(
                "unnamed-live",
                "a_kind_of_a_later_release",
                ConsoleFrameSourceKind::ConsoleEvent,
                ConsoleFrameStatus::Delivered,
                OLD_MS,
            ))
            .await?;
        store.append_if_absent(event("old-second", OLD_MS)).await?;
        let of_the_history = store
            .append_if_absent(frame(
                "unnamed-history",
                "another_kind_of_a_later_release",
                ConsoleFrameSourceKind::SessionHistory,
                ConsoleFrameStatus::Delivered,
                OLD_MS,
            ))
            .await?;
        store.append_if_absent(event("old-third", OLD_MS)).await?;
        store.append_if_absent(event("recent", RECENT_MS)).await?;
        for unnamed in [&of_the_live_stream.frame, &of_the_history.frame] {
            assert!(
                retention_keeps(unnamed),
                "the rule keeps a frame of the kind {}",
                unnamed.kind
            );
        }

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(run.removed, 3, "the three old frames of a named kind go");
        let after = stored(store.as_ref()).await?;
        assert_eq!(
            keys(&after)
                .into_iter()
                .filter(|key| !key.starts_with(RECORD_KEY))
                .collect::<Vec<_>>(),
            ["unnamed-live", "unnamed-history", "recent"]
        );
        for unnamed in [&of_the_live_stream.frame, &of_the_history.frame] {
            assert!(
                after
                    .iter()
                    .any(|frame| frame.dedupe_key == unnamed.dedupe_key
                        && frame.cursor == unnamed.cursor),
                "{} keeps its cursor",
                unnamed.dedupe_key
            );
        }
    }
    Ok(())
}

/// Every kind this release writes into the console log is named: among the
/// kinds a run removes, or among the kinds it keeps. A kind on neither list
/// stays, as a kind of a later release does, and the log then grows by it
/// without anyone having decided so. The agent event kinds and the memory
/// event kinds are read from where they are declared: a new agent event is
/// removable by that list, and a new memory event fails here until it is
/// named. The kinds written by name elsewhere (the console's own, the
/// lifecycle records, a launch's marker) are the two lists of these rows.
#[test]
fn every_kind_this_release_writes_is_named_removable_or_named_kept() {
    let keeps = |kind: &str, source: &ConsoleFrameSourceKind| {
        retention::retention_keeps_kind(kind, Some(source))
    };

    // The live stream's agent events, and the transcript rows that have an
    // agent event's kind.
    for kind in meerkat_contracts::KNOWN_AGENT_EVENT_TYPES {
        for source in [
            ConsoleFrameSourceKind::ConsoleEvent,
            ConsoleFrameSourceKind::SessionHistory,
        ] {
            assert!(
                !keeps(kind, &source),
                "the agent event kind {kind} is removable"
            );
        }
    }

    // The memory events, read from the file that declares them.
    let declared: std::collections::BTreeSet<&str> = include_str!("../memory/events.rs")
        .split('"')
        .filter(|word| {
            word.strip_prefix("memory.").is_some_and(|rest| {
                !rest.is_empty()
                    && rest
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'.' || byte == b'_')
            })
        })
        .collect();
    for known in [
        "memory.conflict.signal",
        "memory.dream.started",
        "memory.hygiene.skipped",
    ] {
        assert!(
            declared.contains(known),
            "the reading of the memory event kinds finds {known}"
        );
    }
    for kind in &declared {
        assert!(
            !keeps(kind, &ConsoleFrameSourceKind::ConsoleEvent),
            "the memory event kind {kind} is named on neither list: name it removable in the retention rule, or kept here and in the reference's table"
        );
    }

    // The kinds written by name: what the console writes of its own and
    // the transcript rows, then the frames a person looks back for.
    let mut removable = removable_kinds();
    removable.extend([
        ("assistant_message", ConsoleFrameSourceKind::SessionHistory),
        ("assistant_image", ConsoleFrameSourceKind::SessionHistory),
        ("assistant_image", ConsoleFrameSourceKind::ConsoleEvent),
        ("system_notice", ConsoleFrameSourceKind::SessionHistory),
        ("user_input", ConsoleFrameSourceKind::ConsoleEvent),
        ("interaction_started", ConsoleFrameSourceKind::ConsoleEvent),
        ("message_delivery_failed", ConsoleFrameSourceKind::Synthetic),
    ]);
    for (kind, source) in &removable {
        assert!(!keeps(kind, source), "{kind} is named removable");
    }
    let mut kept: Vec<(&str, ConsoleFrameSourceKind)> = kept_kinds()
        .into_iter()
        .map(|(kind, source, _)| (kind, source))
        .collect();
    kept.push((
        CONSOLE_LOG_PRUNED_FRAME_KIND,
        ConsoleFrameSourceKind::Synthetic,
    ));
    for (kind, source) in &kept {
        assert!(keeps(kind, source), "{kind} is named kept");
    }
    // A send record and a transcript row share a kind and differ by what
    // wrote them; no other kind is on both lists.
    for (kind, _) in &kept {
        assert!(
            *kind == "user_input" || removable.iter().all(|(other, _)| other != kind),
            "{kind} is on both lists"
        );
    }
}

/// The pause after a step of a run is as long as the step took, and never
/// shorter than the shortest pause: every other reader and writer has the
/// log for at least half of a run, however slow the disk under it.
#[tokio::test(start_paused = true)]
async fn the_pause_after_a_step_is_as_long_as_the_step_took() -> TestResult {
    let each_step = Duration::from_millis(200);
    let watched = Arc::new(WatchedStore::new(true).taking(each_step));
    let store: Arc<dyn ConsoleLogStore> = watched.clone();
    // More old frames than two steps remove.
    for index in 0..2_500 {
        store
            .append_if_absent(event(&format!("old-{index}"), OLD_MS))
            .await?;
    }
    let aggregator = removing(&store)?;

    let began = tokio::time::Instant::now();
    let run = run_at(&aggregator, NOW_MS).await?;
    let took = began.elapsed();

    assert_eq!(run.removed, 2_500);
    assert_eq!(
        watched.walked_on_after().len(),
        3,
        "the run took three steps"
    );
    assert!(
        took >= each_step * 5,
        "three steps and, between them, two pauses as long as a step: {took:?}"
    );
    Ok(())
}

/// A candidate launch takes its census in one step and no more, however
/// long the log: one read of the old end. It counts what the first step of
/// the authoritative launch's run will remove, and the log is what it was.
#[tokio::test]
async fn a_candidate_launch_takes_its_census_in_one_step() -> TestResult {
    let watched = Arc::new(WatchedStore::new(true));
    let store: Arc<dyn ConsoleLogStore> = watched.clone();
    // More old frames than one step counts (a step counts a thousand).
    for index in 0..1_100 {
        store
            .append_if_absent(event(&format!("old-{index}"), OLD_MS))
            .await?;
    }
    let aggregator = MetaConsoleAggregator::new(store.clone());
    aggregator.declare_log_retention(hour(), ConsoleLogRetentionMode::CensusOnly)?;

    let run = run_at(&aggregator, NOW_MS).await?;

    assert_eq!(watched.walked_on_after().len(), 1, "the census is one step");
    assert_eq!(
        run.would_remove,
        Some(1_000),
        "it counts what the first step of a removing run takes"
    );
    assert!(
        run.would_remove_more,
        "and says that further frames would go after them"
    );
    assert_eq!(run.removed, 0);
    assert_eq!(stored(store.as_ref()).await?.len(), 1_100);
    Ok(())
}

/// A frame of the live event stream of the mob `mob`, a mob the gateway
/// hosts beside its own.
fn event_of(key: &str, mob: &meerkat_mob::MobId, timestamp_ms: u64) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: Some(mob.clone()),
        ..event(key, timestamp_ms)
    }
}

/// The newest frame of a mob the gateway hosts beside its own stays,
/// whatever its kind and age: the end of that mob's cursors does not move
/// back under a run. So a reader of that mob who holds the cursor of a
/// frame a run removed is answered, as a reader of the gateway's own mob
/// is, and is never told to start over.
#[tokio::test]
async fn the_newest_frame_of_another_mob_stays_and_its_reader_is_answered() -> TestResult {
    for store in both_stores()? {
        let aggregator = removing(&store)?;
        let second = meerkat_mob::MobId::from("retention-second-mob");
        store.append_if_absent(event("own-old-1", OLD_MS)).await?;
        let removed = store
            .append_if_absent(event_of("second-old-1", &second, OLD_MS))
            .await?;
        let newest = store
            .append_if_absent(event_of("second-old-2", &second, OLD_MS))
            .await?;
        let own_newest = store.append_if_absent(event("own-old-2", OLD_MS)).await?;

        let run = run_at(&aggregator, NOW_MS).await?;
        assert_eq!(
            run.removed, 3,
            "every old frame goes but the newest of the second mob"
        );
        let of_the_second = store
            .query_frames(ConsoleTimelineQuery {
                identity: None,
                mob_id: Some(second.clone()),
                conversation_id: None,
                after: None,
                limit: 100,
            })
            .await?;
        assert_eq!(keys(&of_the_second.frames), ["second-old-2"]);
        assert_eq!(of_the_second.frames[0].cursor, newest.frame.cursor);

        // A reader of the second mob holds the cursor of the removed frame,
        // or of the one that stays: both are answered, with nothing new.
        for cursor in [&removed.frame.cursor, &newest.frame.cursor] {
            let read = aggregator
                .query_mob_timeline_windowed_for(
                    ConsoleTimelineWindowQuery {
                        mob_id: Some(second.clone()),
                        after: Some(cursor.clone()),
                        ..Default::default()
                    },
                    None,
                )
                .await;
            assert!(
                read.as_ref().is_ok_and(|page| page
                    .frames
                    .iter()
                    .all(|frame| frame.cursor.seq() > cursor.seq())),
                "the second mob's reader after {cursor:?} is answered: {read:?}"
            );
        }
        // So is a reader of the gateway's own mob whose newest frame went:
        // the run's record is a later frame of that mob.
        let read = aggregator
            .query_mob_timeline_windowed_for(
                ConsoleTimelineWindowQuery {
                    after: Some(own_newest.frame.cursor.clone()),
                    ..Default::default()
                },
                None,
            )
            .await;
        assert!(
            read.is_ok(),
            "the reader of the gateway's own mob is answered: {read:?}"
        );
    }
    Ok(())
}
