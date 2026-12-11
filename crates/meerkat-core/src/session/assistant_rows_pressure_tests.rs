//! Rows for the sums a transcript buffer keeps of its assistant rows for the
//! pressure estimate: what each seam of the buffer does to them, and that an
//! estimate takes them only for rows of their shape.
//!
//! Every row compares what the buffer answers with the same sums measured
//! again from nothing, and counts the assistant rows that were serialized
//! (a count, not a timing).
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::TranscriptMessages;
use crate::Session;
use crate::agent::compact::{
    AssistantRowsPressure, BoundaryMeasures, estimate_request_bytes, estimate_session_rows_tokens,
    estimate_tokens,
};
use crate::digest_observability::{TranscriptPass, transcript_passes_on_this_thread};
use crate::types::{AssistantBlock, Message, StopReason, UserMessage};
use serde_json::value::RawValue;

fn user(text: &str) -> Message {
    Message::User(UserMessage::text(text))
}

fn assistant(blocks: Vec<AssistantBlock>) -> Message {
    Message::BlockAssistant(crate::BlockAssistantMessage {
        blocks,
        stop_reason: Some(StopReason::EndTurn),
        identity: crate::types::TranscriptMessageIdentity::default(),
        created_at: crate::types::message_timestamp_now(),
        assistant_message_id: None,
    })
}

fn answer(text: &str) -> Message {
    assistant(vec![AssistantBlock::Text {
        text: text.to_string(),
        meta: None,
    }])
}

/// An answer whose text has `len` bytes and serializes longer than an
/// answer of `len` letters: each of its characters is escaped.
fn escaped_answer(len: usize) -> Message {
    answer(&"\"".repeat(len))
}

/// A tool call whose arguments nest deeper than the JSON layer reads: an
/// assistant row that cannot be serialized.
fn nested_call() -> Message {
    let depth = 2 * crate::MAX_JSON_NESTING;
    assistant(vec![AssistantBlock::ToolUse {
        id: "nested-call".to_string(),
        name: "probe".into(),
        args: RawValue::from_string(format!("{}{}", "[".repeat(depth), "]".repeat(depth))).unwrap(),
        meta: None,
    }])
}

/// `count` turns of a request and an answer. The answer of turn `n` is
/// `n + 1` letters, at row `2 * n + 1`.
fn turns(count: usize) -> Vec<Message> {
    (0..count)
        .flat_map(|turn| {
            [
                user(&format!("request {turn}")),
                answer(&"a".repeat(turn + 1)),
            ]
        })
        .collect()
}

/// The sums of the assistant rows of `rows`, measured again from nothing.
fn measured(rows: &[Message]) -> AssistantRowsPressure {
    let mut pressure = AssistantRowsPressure::default();
    for row in rows {
        pressure.absorb(row).expect("the row is serialized");
    }
    pressure
}

/// The assistant rows this thread serialized for a pressure estimate so far.
fn serialized() -> u64 {
    transcript_passes_on_this_thread(TranscriptPass::AssistantRowSerialization).rows
}

fn session_of(rows: Vec<Message>) -> Session {
    let mut session = Session::new();
    for row in rows {
        session.push(row);
    }
    session
}

/// A read measures the assistant rows the buffer was given since the last
/// read and no other: each is serialized once, however often the sums are
/// read and however the rows arrive.
#[test]
fn the_kept_sums_follow_appends_and_serialize_each_assistant_row_once() {
    let mut messages = TranscriptMessages::from_vec(turns(3));
    let before = serialized();
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        3,
        "the first read serializes every assistant row"
    );
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(serialized() - before, 3, "a second read serializes none");

    messages.push(user("one more request"));
    messages.push(answer("an appended answer"));
    messages.extend_batch(vec![user("a batch"), answer("the answer of the batch")]);
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        5,
        "the read after the appends serializes the two appended assistant rows"
    );
}

/// A replacement ends the kept sums, also when the rows that replace the
/// others have their shape: the same number of assistant rows, of blocks
/// and of bytes in them.
#[test]
fn a_replacement_ends_the_kept_sums() {
    let mut messages = TranscriptMessages::from_vec(turns(3));
    let replaced = messages.assistant_rows_pressure().expect("measured");

    // The same rows, each answer's letters replaced by as many characters
    // that are escaped when the row is serialized.
    let same_shape = messages
        .iter()
        .cloned()
        .map(|row| match row {
            Message::BlockAssistant(mut assistant) => {
                for block in &mut assistant.blocks {
                    if let AssistantBlock::Text { text, .. } = block {
                        *text = "\"".repeat(text.len());
                    }
                }
                Message::BlockAssistant(assistant)
            }
            other => other,
        })
        .collect::<Vec<_>>();
    messages.replace(same_shape);
    let kept = messages.assistant_rows_pressure().expect("measured");
    assert_eq!(kept, measured(&messages));
    assert_ne!(
        kept, replaced,
        "the rows that replaced the others weigh more"
    );

    *messages.mutate_in_place() = turns(3);
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages)),
        "an in-place rewrite of unknown shape ends them as well"
    );
    assert_ne!(messages.assistant_rows_pressure(), Some(kept));
}

/// An in-place scan sets the sums aside until it reports. A scan that
/// changed nothing brings them back, a scan that changed only rows they do
/// not cover keeps them, and a scan that changed a row they cover ends
/// them, also when the row it wrote has the shape of the row it replaced.
#[test]
fn an_in_place_scan_keeps_the_sums_of_rows_below_the_lowest_it_changed() {
    let mut messages = TranscriptMessages::from_vec(turns(3));
    assert!(messages.assistant_rows_pressure().is_some());
    let before = serialized();

    let _ = messages.begin_in_place_scan();
    assert_eq!(
        messages.assistant_rows_pressure(),
        None,
        "the buffer vouches for no sum while a scan has not reported"
    );
    messages.finish_in_place_scan(None);
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(serialized() - before, 0, "nothing is serialized again");

    messages.push(user("a late request"));
    messages.push(answer("a late answer"));
    let buffer = messages.begin_in_place_scan_from(6);
    buffer[7] = escaped_answer(13);
    messages.finish_in_place_scan(Some(7));
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1,
        "the assistant rows below the changed row are not serialized again"
    );

    let buffer = messages.begin_in_place_scan();
    buffer[3] = escaped_answer(2);
    messages.finish_in_place_scan(Some(3));
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1 + 4,
        "after a change to a covered row every assistant row is serialized again"
    );

    // The last row the sums cover is a row they cover.
    let last = messages.len() - 1;
    let buffer = messages.begin_in_place_scan_from(last);
    buffer[last] = answer(&"a".repeat(13));
    messages.finish_in_place_scan(Some(last));
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1 + 4 + 4,
        "after a change to the last covered row as well"
    );
}

/// A scan that never reports (its future was dropped) may have changed any
/// row from its lowest row on. The buffer vouches for no sum from then on,
/// and the scan's resolution, when the next scan begins, ends the sums that
/// cover a row it may have changed.
#[test]
fn a_scan_that_never_reports_ends_the_sums_of_the_rows_it_may_have_changed() {
    let mut messages = TranscriptMessages::from_vec(turns(3));
    assert!(messages.assistant_rows_pressure().is_some());
    {
        let buffer = messages.begin_in_place_scan_from(2);
        buffer[3] = escaped_answer(2);
        // No finish call: the scan was dropped here.
    }
    assert_eq!(
        messages.assistant_rows_pressure(),
        None,
        "the buffer vouches for no sum after a scan that did not report"
    );

    let _ = messages.begin_in_place_scan_from(6);
    messages.finish_in_place_scan(None);
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
}

/// A removal is an in-place change from the removed row on: the sums stay
/// when they cover no row from there on, and end otherwise.
#[test]
fn a_removal_ends_the_sums_that_cover_the_removed_row() {
    let mut messages = TranscriptMessages::from_vec(turns(3));
    assert!(messages.assistant_rows_pressure().is_some());
    let before = serialized();

    messages.push(user("a late request"));
    messages.push(answer("a late answer"));
    assert!(messages.remove_row(6).is_some());
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1,
        "the assistant rows before the removed row are not serialized again"
    );

    assert!(messages.remove_row(1).is_some());
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1 + 3,
        "after the removal of a covered row every assistant row is serialized again"
    );

    // The last row the sums cover: they cover the removed row itself.
    let last = messages.len() - 1;
    assert!(matches!(messages[last], Message::BlockAssistant(_)));
    assert!(messages.remove_row(last).is_some());
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        1 + 3 + 2,
        "after the removal of the last covered row as well"
    );
}

/// A clone takes the sums by value, with the rows they are of: what one
/// clone is given afterwards is in its own sums and in no other's.
#[test]
fn clones_keep_their_own_sums() {
    let mut first = TranscriptMessages::from_vec(turns(2));
    assert!(first.assistant_rows_pressure().is_some());
    let mut second = first.clone();
    first.push(answer("an answer"));
    second.push(answer("another answer, a longer one"));

    let of_first = first.assistant_rows_pressure();
    let of_second = second.assistant_rows_pressure();
    assert_eq!(of_first, Some(measured(&first)));
    assert_eq!(of_second, Some(measured(&second)));
    assert_ne!(of_first, of_second);
}

/// An assistant row that cannot be serialized ends the read: the buffer
/// vouches for no sum while it holds the row. The rows before it stay
/// measured, and once the row is gone the sums go on from them.
#[test]
fn an_assistant_row_that_cannot_be_serialized_ends_the_read() {
    let mut rows = turns(2);
    rows.push(nested_call());
    rows.push(answer("after it"));
    let mut messages = TranscriptMessages::from_vec(rows);
    let before = serialized();
    assert_eq!(messages.assistant_rows_pressure(), None);
    assert_eq!(serialized() - before, 2, "the rows before it are measured");
    assert_eq!(messages.assistant_rows_pressure(), None);
    assert_eq!(serialized() - before, 2, "and not serialized again");

    assert!(messages.remove_row(4).is_some());
    assert_eq!(
        messages.assistant_rows_pressure(),
        Some(measured(&messages))
    );
    assert_eq!(
        serialized() - before,
        3,
        "the read goes on from the row that took its place"
    );
}

/// The measures of rows that carry a session's assistant rows are those of
/// a full walk of the rows, whatever the other rows are, and they serialize
/// no assistant row the buffer has measured.
#[test]
fn an_estimate_of_a_sessions_rows_is_the_full_walks() {
    let session = session_of(turns(4));
    // What a request is composed of: the session's rows, with a row before
    // them, one changed between them and one after them, none of them an
    // assistant row.
    let mut request = session.messages().to_vec();
    request.insert(0, user("a row before the transcript's"));
    request[3] = user(&"a longer request ".repeat(40));
    request.push(user("a row after the transcript's"));

    let before = serialized();
    assert_eq!(
        BoundaryMeasures::of_session(&session, &request),
        BoundaryMeasures::of(&request)
    );
    assert_eq!(
        serialized() - before,
        4 + 4,
        "the buffer measures its four assistant rows, and the full walk serializes them"
    );
    assert_eq!(
        BoundaryMeasures::of_session(&session, &request),
        BoundaryMeasures::of(&request)
    );
    assert_eq!(
        serialized() - before,
        4 + 4 + 4,
        "only the full walk serializes them again"
    );
}

/// An estimate takes the kept sums only when the assistant rows it was
/// handed have the shape of the buffer's: as many rows, as many blocks, and
/// the same bytes in them. Otherwise it walks the rows in full.
#[test]
fn an_estimate_takes_the_kept_sums_only_for_rows_of_their_shape() {
    let session = session_of(turns(4));
    let rows = session.messages().to_vec();
    assert_eq!(
        BoundaryMeasures::of_session(&session, &rows),
        BoundaryMeasures::of(&rows)
    );

    // The assistant rows an estimate of `request` serialized: none when it
    // took the kept sums.
    let serialized_for = |request: &[Message]| {
        let before = serialized();
        let measures = BoundaryMeasures::of_session(&session, request);
        let serialized = serialized() - before;
        assert_eq!(measures, BoundaryMeasures::of(request));
        serialized
    };
    assert_eq!(serialized_for(&rows), 0, "the buffer's own rows");

    let mut one_less = rows.clone();
    one_less.remove(1);
    assert_eq!(serialized_for(&one_less), 3, "an assistant row less");

    let mut an_empty_row_more = rows.clone();
    an_empty_row_more.push(assistant(Vec::new()));
    assert_eq!(
        serialized_for(&an_empty_row_more),
        5,
        "the same blocks and bytes in one row more"
    );

    let mut a_block_more = rows.clone();
    a_block_more[3] = assistant(vec![
        AssistantBlock::Text {
            text: "a".to_string(),
            meta: None,
        },
        AssistantBlock::Text {
            text: "a".to_string(),
            meta: None,
        },
    ]);
    assert_eq!(
        serialized_for(&a_block_more),
        4,
        "the same rows and bytes in one block more"
    );

    let mut another_length = rows.clone();
    another_length[3] = answer("aaa");
    assert_eq!(
        serialized_for(&another_length),
        4,
        "the same rows and blocks, one of another length"
    );
}

/// The one case the shape does not tell: an assistant row rewritten into
/// another of the same lengths. The kept sums are taken for such rows. No
/// step of the model's view or of a request does that to an assistant row,
/// and a test build, which checks every estimate that took the sums, stops
/// here.
#[test]
#[should_panic(expected = "assistant rows that are not the rows it was handed")]
fn rows_rewritten_to_equal_lengths_have_the_shape_of_the_kept_rows() {
    let session = session_of(turns(4));
    let mut request = session.messages().to_vec();
    request[1] = answer("b");
    let _ = BoundaryMeasures::of_session(&session, &request);
}

/// Rows that cannot be measured fail an estimate that could take the kept
/// sums as they fail the full walk: with the same error, in tokens, in
/// bytes and in the measures a compaction check reads.
#[test]
fn an_estimate_of_rows_that_cannot_be_measured_fails_as_the_full_walk_does() {
    let mut rows = turns(2);
    rows.push(nested_call());
    let session = session_of(rows);
    let rows = session.messages().to_vec();

    let full = estimate_tokens(&rows)
        .expect_err("the full walk cannot measure the row")
        .to_string();
    assert_eq!(
        estimate_request_bytes(&rows)
            .expect_err("nor in bytes")
            .to_string(),
        full
    );
    assert_eq!(
        estimate_session_rows_tokens(&session, &rows)
            .expect_err("the estimate of the session's rows cannot either")
            .to_string(),
        full
    );
    assert_eq!(
        BoundaryMeasures::of_session(&session, &rows),
        BoundaryMeasures::of(&rows)
    );
}
