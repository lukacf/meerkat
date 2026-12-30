//! How deep a free value may nest and still read back from the durable
//! event log.
//!
//! The JSON layer reads a document whose arrays and objects nest at most
//! 127 deep. An event row keeps free values inside the event it holds: the
//! arguments of a tool call, a tool result's structured data, a structured
//! output, the payload of a hook's denial. The row nests each of them deeper
//! than the value nests alone, so the deepest value that reads back is 127
//! less the levels the row adds.
//!
//! JSON that comes from outside is taken only when its arrays and objects
//! nest no deeper than the bound of `meerkat_core`'s entry check. These
//! rows hold the room that bound relies on: an event of each kind, its free
//! value nested to the bound and 8 levels more, is appended, a fresh store
//! over the same files reads it back as it was; and the levels a row adds
//! around each kind are pinned, so that a new wrapper shows here.

#![cfg(feature = "session-store")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_core::event::{AgentEvent, ToolCallArguments};
use meerkat_core::hooks::{HookId, HookPoint, HookReasonCode};
use meerkat_core::types::{ContentBlock, SessionId};
use meerkat_session::event_store::{EventStore, FileEventStore};
use serde_json::value::RawValue;
use serde_json::{Value, json};

/// The deepest nesting of arrays and objects that is taken from outside.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;
/// The room that must stay between the bound, with the levels a stored
/// document adds, and what the JSON layer reads.
const ROOM: usize = 8;
/// The deepest nesting the JSON layer reads.
const READ_BY_THE_JSON_LAYER: usize = 127;

/// A value whose arrays and objects nest `depth` deep, built in memory.
fn value_nested(depth: usize) -> Value {
    let mut value = json!(1);
    for _ in 1..depth {
        value = Value::Array(vec![value]);
    }
    json!({ "rows": value })
}

/// The same value as raw JSON text.
fn raw_nested(depth: usize) -> Box<RawValue> {
    RawValue::from_string(format!(
        "{{\"rows\":{}1{}}}",
        "[".repeat(depth - 1),
        "]".repeat(depth - 1)
    ))
    .expect("the text is taken as raw JSON")
}

/// What carries the free value in an event.
#[derive(Debug, Clone, Copy)]
enum Carrier {
    ToolCallArguments,
    ToolResultStructuredData,
    StructuredOutput,
    HookDenialPayload,
}

const CARRIERS: [Carrier; 4] = [
    Carrier::ToolCallArguments,
    Carrier::ToolResultStructuredData,
    Carrier::StructuredOutput,
    Carrier::HookDenialPayload,
];

/// The levels an event row adds around each kind of free value: the row,
/// the event, and for a tool result its content and the block.
fn levels_around(carrier: Carrier) -> usize {
    match carrier {
        Carrier::ToolCallArguments | Carrier::StructuredOutput | Carrier::HookDenialPayload => 2,
        Carrier::ToolResultStructuredData => 4,
    }
}

fn event_holding(carrier: Carrier, session_id: &SessionId, depth: usize) -> AgentEvent {
    match carrier {
        Carrier::ToolCallArguments => AgentEvent::ToolCallRequested {
            id: "call-1".to_string(),
            name: "probe".to_string(),
            args: ToolCallArguments::from_value(value_nested(depth))
                .expect("an object is taken as arguments"),
        },
        Carrier::ToolResultStructuredData => AgentEvent::ToolResultReceived {
            id: "call-1".to_string(),
            name: "probe".to_string(),
            content: vec![ContentBlock::Structured {
                data: raw_nested(depth),
            }],
            is_error: false,
        },
        Carrier::StructuredOutput => AgentEvent::ExtractionSucceeded {
            session_id: session_id.clone(),
            structured_output: value_nested(depth),
            schema_warnings: None,
            request_usage: Vec::new(),
            origin: Default::default(),
        },
        Carrier::HookDenialPayload => AgentEvent::HookDenied {
            hook_id: HookId::new("guard"),
            point: HookPoint::PreToolExecution,
            reason_code: HookReasonCode::PolicyViolation,
            message: "denied".to_string(),
            payload: Some(value_nested(depth)),
        },
    }
}

/// Append an event that holds a value nested `depth` deep to a fresh log,
/// and read the log with a fresh store over the same files. `true` when the
/// one row reads back.
async fn reads_back_from_a_fresh_store(carrier: Carrier, depth: usize) -> bool {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("events");
    let session_id = SessionId::new();
    let event = event_holding(carrier, &session_id, depth);

    let store = FileEventStore::new(&root);
    if store
        .append(&session_id, std::slice::from_ref(&event))
        .await
        .is_err()
    {
        return false;
    }
    drop(store);

    let reader = FileEventStore::new(&root);
    match reader.read_from(&session_id, 0).await {
        Ok(rows) => {
            rows.len() == 1
                && serde_json::to_string(&rows[0].event).ok() == serde_json::to_string(&event).ok()
        }
        Err(_) => false,
    }
}

/// An event of each kind, its free value nested to the bound and the room
/// beyond it, is appended and reads back from a fresh store.
#[tokio::test]
async fn an_event_holding_a_value_nested_to_the_bound_reads_back_from_a_fresh_store() {
    for carrier in CARRIERS {
        for depth in [NESTING_BOUND, NESTING_BOUND + ROOM] {
            assert!(
                reads_back_from_a_fresh_store(carrier, depth).await,
                "{carrier:?} nested {depth} deep reads back from a fresh store"
            );
        }
    }
}

/// The levels an event row adds around each kind of free value, measured:
/// the deepest value that reads back is what the JSON layer reads less those
/// levels. A change that nests a kind deeper in the row shows here; the
/// bound of the entry check must keep [`ROOM`] under the deepest of them.
#[tokio::test]
async fn an_event_row_adds_the_levels_the_bound_leaves_room_for() {
    for carrier in CARRIERS {
        let mut deepest = None;
        for depth in (NESTING_BOUND..=READ_BY_THE_JSON_LAYER + 1).rev() {
            if reads_back_from_a_fresh_store(carrier, depth).await {
                deepest = Some(depth);
                break;
            }
        }
        let deepest = deepest.unwrap_or_else(|| panic!("{carrier:?}: no depth reads back"));
        assert_eq!(
            READ_BY_THE_JSON_LAYER - deepest,
            levels_around(carrier),
            "{carrier:?}: the deepest value that reads back nests {deepest} deep"
        );
        assert!(
            NESTING_BOUND + levels_around(carrier) + ROOM <= READ_BY_THE_JSON_LAYER,
            "{carrier:?}: the bound leaves room"
        );
    }
}
