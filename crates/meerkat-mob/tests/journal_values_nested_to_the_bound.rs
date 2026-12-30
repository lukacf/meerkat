//! How deep a free value may nest and still read back from a mob's journal.
//!
//! The JSON layer reads a document whose arrays and objects nest at most
//! 127 deep. A journal row keeps free values inside the event it holds: a
//! flow's parameters, a step's output, and the outputs of a flow's steps in
//! the output of the flow. The row nests each of them deeper than the value
//! nests alone, so the deepest value that reads back is 127 less the levels
//! the row adds.
//!
//! JSON that comes from outside is taken only when its arrays and objects
//! nest no deeper than the bound of `meerkat_core`'s entry check. These
//! rows hold the room that bound relies on: an event of each kind, its free
//! value nested to the bound and 8 levels more, is appended, the store is
//! opened again, and the journal replays it as it was; and the levels a row
//! adds around each kind are pinned, so that a new wrapper shows here.

#![cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_mob::{
    AgentIdentity, AgentRuntimeId, FlowId, Generation, MobEventKind, MobEventStore, MobId,
    NewMobEvent, RunId, SqliteMobStores, StepId,
};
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

/// What carries the free value in a journal row.
#[derive(Debug, Clone, Copy)]
enum Carrier {
    FlowParameters,
    StepOutput,
    /// A step's output inside the output of its flow, where the runtime
    /// keeps the outputs of a flow's steps under their step ids.
    StepOutputInTheFlowOutput,
}

const CARRIERS: [Carrier; 3] = [
    Carrier::FlowParameters,
    Carrier::StepOutput,
    Carrier::StepOutputInTheFlowOutput,
];

/// The levels a journal row adds around each kind of free value: the row,
/// the event, its kind, and for a flow's output the steps and their ids.
fn levels_around(carrier: Carrier) -> usize {
    match carrier {
        Carrier::FlowParameters | Carrier::StepOutput => 3,
        Carrier::StepOutputInTheFlowOutput => 5,
    }
}

fn kind_holding(carrier: Carrier, depth: usize) -> MobEventKind {
    match carrier {
        Carrier::FlowParameters => MobEventKind::FlowStarted {
            run_id: RunId::new(),
            flow_id: FlowId::from("review"),
            params: value_nested(depth),
        },
        Carrier::StepOutput => MobEventKind::StepTargetCompleted {
            run_id: RunId::new(),
            step_id: StepId::from("collect"),
            target: AgentRuntimeId::new(AgentIdentity::from("worker"), Generation::new(1)),
            output: Some(value_nested(depth)),
            remote_turn_obligation: None,
        },
        Carrier::StepOutputInTheFlowOutput => MobEventKind::FlowCompleted {
            run_id: RunId::new(),
            flow_id: FlowId::from("review"),
            structured_output: Some(json!({ "steps": { "collect": value_nested(depth) } })),
        },
    }
}

/// Append an event that holds a value nested `depth` deep to a fresh
/// journal, open the store again, and replay the journal. `true` when the
/// one event reads back as it was appended.
async fn reads_back_after_a_reopen(carrier: Carrier, depth: usize) -> bool {
    let directory = tempfile::tempdir().expect("temporary SQLite store");
    let path = directory.path().join("mob.db");
    let mob = MobId::from("nested");
    let kind = kind_holding(carrier, depth);
    let appended = serde_json::to_string(&kind).expect("the event kind is written");

    let events = SqliteMobStores::open(&path)
        .expect("open the mob store")
        .event_store();
    if events
        .append(NewMobEvent::for_test(mob.clone(), kind))
        .await
        .is_err()
    {
        return false;
    }
    drop(events);

    let events = SqliteMobStores::open(&path)
        .expect("open the mob store again")
        .event_store();
    match events.replay_all().await {
        Ok(replayed) => {
            replayed.len() == 1
                && serde_json::to_string(&replayed[0].kind).ok().as_deref() == Some(&appended)
        }
        Err(_) => false,
    }
}

/// An event of each kind, its free value nested to the bound and the room
/// beyond it, is appended and replays after the store is opened again.
#[tokio::test]
async fn a_journal_row_holding_a_value_nested_to_the_bound_replays_after_a_reopen() {
    for carrier in CARRIERS {
        for depth in [NESTING_BOUND, NESTING_BOUND + ROOM] {
            assert!(
                reads_back_after_a_reopen(carrier, depth).await,
                "{carrier:?} nested {depth} deep replays after a reopen"
            );
        }
    }
}

/// The levels a journal row adds around each kind of free value, measured:
/// the deepest value that reads back is what the JSON layer reads less those
/// levels. A change that nests a kind deeper in the row shows here; the
/// bound of the entry check must keep [`ROOM`] under the deepest of them.
#[tokio::test]
async fn a_journal_row_adds_the_levels_the_bound_leaves_room_for() {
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
