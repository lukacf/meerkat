//! How deep a free value may nest and still read back from the SQLite
//! session store.
//!
//! The JSON layer reads a document whose arrays and objects nest at most
//! 127 deep. A session keeps free values inside its messages: the arguments
//! of a tool call, a tool result's structured data, the content of a tool a
//! provider runs itself, structured content of a user message. The stored
//! document nests each of them deeper than the value nests alone, and a
//! transcript rewrite keeps the messages it replaced with deeper still, so
//! the deepest value that reads back is 127 less the levels the document
//! adds.
//!
//! JSON that comes from outside is taken only when its arrays and objects
//! nest no deeper than the bound of `meerkat_core`'s entry check. These
//! rows hold the room that bound relies on: each kind of free value, nested
//! to the bound and 8 levels more, is saved, the store is opened again, and
//! the session reads back as it was; and the levels the stored document adds
//! around each kind are pinned, so that a new wrapper shows here.

#![cfg(feature = "sqlite")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use meerkat_core::types::{AssistantBlock, BlockAssistantMessage, ContentBlock, ToolResult};
use meerkat_core::{
    Message, Session, SessionStore, StopReason, TranscriptRewriteReason,
    TranscriptRewriteSelection, UserMessage,
};
use meerkat_store::SqliteSessionStore;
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

/// What carries the free value in a session.
#[derive(Debug, Clone, Copy)]
enum Carrier {
    ToolCallArguments,
    ToolResultStructuredData,
    ProviderToolContent,
    UserStructuredContent,
    /// A tool result's structured data in the messages a transcript rewrite
    /// put in the place of others: the session keeps them with the rewrite.
    ToolResultInARewrite,
}

/// The levels the stored session document adds around each kind of free
/// value: its messages, a message, its blocks or results, a block, and the
/// member that holds the value; and for a rewrite, the history that keeps
/// the rewrite's messages.
fn levels_around(carrier: Carrier) -> usize {
    match carrier {
        Carrier::ToolCallArguments | Carrier::ProviderToolContent => 6,
        Carrier::ToolResultStructuredData => 7,
        Carrier::UserStructuredContent => 5,
        Carrier::ToolResultInARewrite => 12,
    }
}

const CARRIERS: [Carrier; 5] = [
    Carrier::ToolCallArguments,
    Carrier::ToolResultStructuredData,
    Carrier::ProviderToolContent,
    Carrier::UserStructuredContent,
    Carrier::ToolResultInARewrite,
];

fn tool_call(arguments: Box<RawValue>) -> Message {
    Message::BlockAssistant(BlockAssistantMessage::new(
        vec![AssistantBlock::ToolUse {
            id: "call-1".to_string(),
            name: "probe".into(),
            args: arguments,
            meta: None,
        }],
        StopReason::ToolUse,
    ))
}

fn no_arguments() -> Box<RawValue> {
    RawValue::from_string("{}".to_string()).expect("raw JSON")
}

fn tool_result(data: Box<RawValue>) -> Message {
    Message::tool_results(vec![ToolResult::with_blocks(
        "call-1".to_string(),
        vec![ContentBlock::Structured { data }],
        false,
    )])
}

/// Save a session that holds a value nested `depth` deep in the store at
/// `path`. `None` when the store, or the session itself, does not take it.
async fn save_holding(path: &std::path::Path, carrier: Carrier, depth: usize) -> Option<Session> {
    let store = SqliteSessionStore::open(path).expect("open");
    let mut session = Session::new();
    session.push(Message::User(UserMessage::text("start".to_string())));
    match carrier {
        Carrier::ToolCallArguments => {
            session.push(tool_call(raw_nested(depth)));
        }
        Carrier::ToolResultStructuredData => {
            session.push(tool_call(no_arguments()));
            session.push(tool_result(raw_nested(depth)));
        }
        Carrier::ProviderToolContent => {
            session.push(Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ServerToolContent {
                    id: Some("srv_1".to_string()),
                    kind: meerkat_core::ServerToolKind::WebSearch,
                    content: value_nested(depth),
                    meta: None,
                }],
                StopReason::EndTurn,
            )));
        }
        Carrier::UserStructuredContent => {
            session.push(Message::User(UserMessage::with_blocks(vec![
                ContentBlock::Text {
                    text: "see the data".to_string(),
                },
                ContentBlock::Structured {
                    data: raw_nested(depth),
                },
            ])));
        }
        Carrier::ToolResultInARewrite => {
            session.push(Message::User(UserMessage::text("more".to_string())));
            store.save(&session).await.expect("the session is saved");
            let commit = session
                .commit_transcript_rewrite(
                    TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                    vec![
                        Message::User(UserMessage::text("summary".to_string())),
                        tool_call(no_arguments()),
                        tool_result(raw_nested(depth)),
                    ],
                    TranscriptRewriteReason::new("a rewrite that keeps a tool result"),
                    None,
                    None,
                )
                .ok()?;
            store
                .save_transcript_rewrite(&session, &commit)
                .await
                .ok()?;
            return Some(session);
        }
    }
    store.save(&session).await.ok()?;
    Some(session)
}

/// Save a session that holds a value nested `depth` deep in a fresh store,
/// open the store again, and load the session. `true` when it reads back as
/// it was saved.
async fn reads_back_after_a_reopen(carrier: Carrier, depth: usize) -> bool {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("sessions.sqlite3");
    let Some(session) = save_holding(&path, carrier, depth).await else {
        return false;
    };

    let store = SqliteSessionStore::open(&path).expect("open again");
    match store.load(session.id()).await {
        Ok(Some(loaded)) => loaded.messages() == session.messages(),
        Ok(None) | Err(_) => false,
    }
}

/// Each kind of free value, nested to the bound and the room beyond it, is
/// saved and reads back after the store is opened again.
#[tokio::test]
async fn a_session_holding_a_value_nested_to_the_bound_reads_back_after_a_reopen() {
    for carrier in CARRIERS {
        for depth in [NESTING_BOUND, NESTING_BOUND + ROOM] {
            assert!(
                reads_back_after_a_reopen(carrier, depth).await,
                "{carrier:?} nested {depth} deep reads back after a reopen"
            );
        }
    }
}

/// The levels the stored session document adds around each kind of free
/// value, measured: the deepest value that reads back is what the JSON
/// layer reads less those levels. A change that nests a kind deeper in the
/// stored document shows here; the bound of the entry check must keep
/// [`ROOM`] under the deepest of them.
#[tokio::test]
async fn the_stored_session_document_adds_the_levels_the_bound_leaves_room_for() {
    for carrier in CARRIERS {
        let mut deepest = None;
        for depth in (NESTING_BOUND..=READ_BY_THE_JSON_LAYER + 1).rev() {
            if reads_back_after_a_reopen(carrier, depth).await {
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
