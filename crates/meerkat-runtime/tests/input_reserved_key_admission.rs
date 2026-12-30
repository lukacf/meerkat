//! An input in which a free JSON value uses an object key that begins with
//! `$serde_json::private::` is refused when it is admitted, before anything
//! is stored. The JSON layer reserves that namespace for values of its own:
//! a value that uses such a key is written and is not read back as written.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use chrono::Utc;
use meerkat_core::BlobStore;
use meerkat_core::lifecycle::InputId;
use meerkat_core::types::SessionId;
use meerkat_runtime::store::InputStateRow;
use meerkat_runtime::{
    ExternalEventInput, Input, InputDurability, InputHeader, InputOrigin, InputVisibility,
    LogicalRuntimeId, MeerkatMachine, PromptInput, RuntimeDriverError, RuntimeStore,
    SessionServiceRuntimeExt,
};
use meerkat_store::MemoryBlobStore;
use serde_json::{Value, json};

/// The reserved namespace as a refusal names it.
const RESERVED_NAMESPACE: &str = "`$serde_json::private::`";

/// Free values that use a reserved key. Each is built in memory, so it holds
/// the key whatever a reader of JSON text would make of it.
fn values_with_a_reserved_key() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the reserved key behind another key",
            json!({ "query": "private-notes", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "the reserved key behind a key that sorts before it",
            json!({ "!query": "private-notes", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "the reserved key alone",
            json!({ "$serde_json::private::RawValue": "{\"query\":\"private-notes\"}" }),
        ),
        (
            "another key of the reserved namespace",
            json!({ "$serde_json::private::Other": "private-notes" }),
        ),
        (
            "the reserved key deep in an array",
            json!({ "rows": [1, { "query": "private-notes", "$serde_json::private::RawValue": "x" }] }),
        ),
    ]
}

/// Free values that only resemble one with a reserved key.
fn values_without_a_reserved_key() -> Vec<(&'static str, Value)> {
    vec![
        ("no such key", json!({ "query": "x" })),
        (
            "shorter prefixes of the namespace",
            json!({ "$serde_json": 1, "$serde_json::private": 2 }),
        ),
        (
            "the namespace in another case",
            json!({ "$SERDE_JSON::PRIVATE::RawValue": 1 }),
        ),
        (
            "the namespace inside a string value",
            json!({ "query": "$serde_json::private::RawValue", "rows": ["$serde_json::private::"] }),
        ),
    ]
}

/// One runtime store, and how a host opens it again after a restart.
struct Backend {
    name: &'static str,
    open: Box<dyn Fn() -> Arc<dyn RuntimeStore>>,
    _directory: Option<tempfile::TempDir>,
}

fn backends() -> Vec<Backend> {
    let shared: Arc<dyn RuntimeStore> = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    #[allow(unused_mut)]
    let mut backends = vec![Backend {
        name: "in-memory store",
        open: Box::new(move || Arc::clone(&shared)),
        _directory: None,
    }];
    #[cfg(feature = "sqlite-store")]
    {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let path = directory.path().join("runtime.sqlite3");
        backends.push(Backend {
            name: "SQLite store",
            open: Box::new(move || {
                Arc::new(
                    meerkat_runtime::store::SqliteRuntimeStore::new(path.clone())
                        .expect("a runtime database"),
                )
            }),
            _directory: Some(directory),
        });
    }
    backends
}

fn blobs() -> Arc<dyn BlobStore> {
    Arc::new(MemoryBlobStore::new())
}

fn header(source: InputOrigin, key: Option<&str>) -> InputHeader {
    InputHeader {
        ingress_context: None,
        retained_resume: None,
        authority_association: None,
        id: InputId::new(),
        timestamp: Utc::now(),
        source,
        durability: InputDurability::Durable,
        visibility: InputVisibility::default(),
        idempotency_key: key.map(meerkat_runtime::identifiers::IdempotencyKey::new),
        supersession_key: None,
        correlation_id: None,
        requester: None,
    }
}

fn prompt(text: &str) -> Input {
    Input::Prompt(PromptInput {
        injected_context: Vec::new(),
        header: header(InputOrigin::Operator, None),
        content: text.into(),
        typed_turn_appends: Vec::new(),
        turn_metadata: None,
    })
}

fn external_event(payload: Value, key: Option<&str>) -> Input {
    Input::ExternalEvent(ExternalEventInput {
        objective_id: None,
        header: header(
            InputOrigin::External {
                source_name: "ping".to_string(),
            },
            key,
        ),
        event_type: "ping".to_string(),
        payload,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        render_metadata: None,
        blocks: None,
    })
}

/// A terminal peer response whose result is `result`.
fn terminal_peer_response(result: Value) -> Input {
    meerkat_runtime::peer_response_terminal_input(
        meerkat_core::comms::PeerId::from_uuid(uuid::Uuid::new_v4()),
        None,
        meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
        meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
        result,
    )
}

async fn machine_with_a_session(
    store: &Arc<dyn RuntimeStore>,
) -> (MeerkatMachine, SessionId, LogicalRuntimeId) {
    let machine =
        MeerkatMachine::persistent(Arc::clone(store), blobs()).expect("a persistent machine");
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("the session registers");
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    (machine, session_id, runtime_id)
}

/// The refusal of an input for a reserved key: a validation failure that
/// names the namespace and holds nothing of the refused value.
fn assert_refused_for_a_reserved_key<T: std::fmt::Debug>(
    outcome: Result<T, RuntimeDriverError>,
    what: &str,
) {
    match outcome {
        Err(RuntimeDriverError::ValidationFailed { reason }) => {
            assert!(
                reason.contains(RESERVED_NAMESPACE),
                "{what}: the refusal names the reserved namespace: {reason}"
            );
            assert!(
                !reason.contains("private-notes") && !reason.contains("RawValue"),
                "{what}: the refusal holds nothing of the refused value: {reason}"
            );
        }
        other => panic!("{what}: refused as a validation failure, got {other:?}"),
    }
}

async fn stored_rows(
    store: &Arc<dyn RuntimeStore>,
    runtime_id: &LogicalRuntimeId,
) -> Vec<InputStateRow> {
    store
        .load_input_states(runtime_id)
        .await
        .expect("the store lists the runtime's input rows")
}

/// An external event whose payload uses a reserved key is refused wherever
/// the key stands, and nothing of it is stored or queued.
#[tokio::test]
async fn an_event_whose_payload_uses_a_reserved_key_is_refused_and_nothing_is_stored() {
    for backend in backends() {
        for (case, payload) in values_with_a_reserved_key() {
            let what = format!("{}, {case}", backend.name);
            let store = (backend.open)();
            let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

            assert_refused_for_a_reserved_key(
                machine
                    .accept_input_without_wake(&session_id, external_event(payload.clone(), None))
                    .await,
                &what,
            );
            assert_refused_for_a_reserved_key(
                machine
                    .accept_input(&session_id, external_event(payload, None))
                    .await,
                &what,
            );
            assert!(
                stored_rows(&store, &runtime_id).await.is_empty(),
                "{what}: no input row is stored"
            );
            assert!(
                machine
                    .list_active_inputs(&session_id)
                    .await
                    .expect("the active inputs")
                    .is_empty(),
                "{what}: nothing is queued"
            );
        }
    }
}

/// A terminal peer response whose result uses a reserved key is refused the
/// same way.
#[tokio::test]
async fn a_terminal_peer_response_whose_result_uses_a_reserved_key_is_refused_and_nothing_is_stored()
 {
    for backend in backends() {
        for (case, result) in values_with_a_reserved_key() {
            let what = format!("{}, {case}", backend.name);
            let store = (backend.open)();
            let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

            assert_refused_for_a_reserved_key(
                machine
                    .accept_input(&session_id, terminal_peer_response(result))
                    .await,
                &what,
            );
            assert!(
                stored_rows(&store, &runtime_id).await.is_empty(),
                "{what}: no input row is stored"
            );
        }
    }
}

/// A payload that only resembles one with a reserved key is admitted, and its
/// stored row reads back.
#[tokio::test]
async fn an_event_whose_payload_only_resembles_a_reserved_key_is_admitted() {
    for backend in backends() {
        for (case, payload) in values_without_a_reserved_key() {
            let what = format!("{}, {case}", backend.name);
            let store = (backend.open)();
            let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

            let outcome = machine
                .accept_input_without_wake(&session_id, external_event(payload, None))
                .await
                .unwrap_or_else(|error| panic!("{what}: the event is admitted: {error}"));
            assert!(outcome.is_accepted(), "{what}: {outcome:?}");
            let rows = stored_rows(&store, &runtime_id).await;
            assert_eq!(rows.len(), 1, "{what}: one input row is stored");
            assert!(
                matches!(rows[0], InputStateRow::Decoded(_)),
                "{what}: the stored row reads back: {:?}",
                rows[0]
            );
        }
    }
}

/// The idempotency key of a refused event is not recorded: a later event
/// under the same key is admitted as a first delivery.
#[tokio::test]
async fn the_idempotency_key_of_a_refused_event_is_not_recorded() {
    for backend in backends() {
        let what = backend.name;
        let store = (backend.open)();
        let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;
        let (_, refused) = values_with_a_reserved_key().remove(0);

        assert_refused_for_a_reserved_key(
            machine
                .accept_input_without_wake(&session_id, external_event(refused, Some("delivery-1")))
                .await,
            what,
        );
        let outcome = machine
            .accept_input_without_wake(
                &session_id,
                external_event(json!({ "query": "x" }), Some("delivery-1")),
            )
            .await
            .unwrap_or_else(|error| panic!("{what}: the later event is admitted: {error}"));
        assert!(
            outcome.is_accepted(),
            "{what}: the later event under the same key is a first delivery: {outcome:?}"
        );
        assert_eq!(
            stored_rows(&store, &runtime_id).await.len(),
            1,
            "{what}: only the admitted event is stored"
        );
    }
}

/// A session that was sent a refused event takes its next input, and after a
/// restart it registers again and takes another.
#[tokio::test]
async fn a_session_that_was_sent_a_refused_event_takes_its_next_input_and_restarts() {
    for backend in backends() {
        let what = backend.name;
        let store = (backend.open)();
        let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;
        let (_, refused) = values_with_a_reserved_key().remove(0);

        assert_refused_for_a_reserved_key(
            machine
                .accept_input_without_wake(&session_id, external_event(refused, None))
                .await,
            what,
        );
        let next = prompt("the next message");
        let next_id = next.id().clone();
        let outcome = machine
            .accept_input(&session_id, next)
            .await
            .unwrap_or_else(|error| panic!("{what}: the next input is admitted: {error}"));
        assert!(outcome.is_accepted(), "{what}: {outcome:?}");

        drop(machine);
        drop(store);
        let store = (backend.open)();
        let machine =
            MeerkatMachine::persistent(Arc::clone(&store), blobs()).expect("a persistent machine");
        machine
            .register_session(session_id.clone())
            .await
            .unwrap_or_else(|error| {
                panic!("{what}: the session registers after a restart: {error}")
            });
        assert_eq!(
            machine
                .list_active_inputs(&session_id)
                .await
                .expect("the active inputs"),
            vec![next_id],
            "{what}: the admitted input is still queued after the restart"
        );
        let outcome = machine
            .accept_input(&session_id, prompt("after the restart"))
            .await
            .unwrap_or_else(|error| {
                panic!("{what}: an input after the restart is admitted: {error}")
            });
        assert!(outcome.is_accepted(), "{what}: {outcome:?}");
        assert!(
            stored_rows(&store, &runtime_id)
                .await
                .iter()
                .all(|row| matches!(row, InputStateRow::Decoded(_))),
            "{what}: every stored row reads back"
        );
    }
}

/// A peer request whose params use a reserved key.
fn peer_request(params: Value) -> Input {
    Input::Peer(meerkat_runtime::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: header(
            InputOrigin::Peer {
                peer_id: "requester".into(),
                display_identity: None,
                runtime_id: None,
            },
            None,
        ),
        convention: Some(meerkat_runtime::PeerConvention::Request {
            request_id: "request-1".to_string(),
            intent: "lookup".to_string(),
        }),
        content: "from a peer".into(),
        payload: Some(params),
        handling_mode: None,
        in_reply_to: None,
    })
}

/// What a peer sends is refused the same way: a request whose params use a
/// reserved key is not admitted, and nothing of it is stored or queued. A
/// request whose params only resemble such a key is admitted.
#[tokio::test]
async fn a_peer_request_whose_params_use_a_reserved_key_is_refused_and_nothing_is_stored() {
    for backend in backends() {
        for (case, params) in values_with_a_reserved_key() {
            let what = format!("{}, {case}", backend.name);
            let store = (backend.open)();
            let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

            assert_refused_for_a_reserved_key(
                machine
                    .accept_input_without_wake(&session_id, peer_request(params))
                    .await,
                &what,
            );
            assert!(
                stored_rows(&store, &runtime_id).await.is_empty(),
                "{what}: no input row is stored"
            );
            assert!(
                machine
                    .list_active_inputs(&session_id)
                    .await
                    .expect("the active inputs")
                    .is_empty(),
                "{what}: nothing is queued"
            );
        }

        for (case, params) in values_without_a_reserved_key() {
            let what = format!("{}, {case}", backend.name);
            let store = (backend.open)();
            let (machine, session_id, _runtime_id) = machine_with_a_session(&store).await;
            let outcome = machine
                .accept_input_without_wake(&session_id, peer_request(params))
                .await
                .unwrap_or_else(|error| panic!("{what}: the request is admitted: {error}"));
            assert!(outcome.is_accepted(), "{what}: {outcome:?}");
        }
    }
}

/// How often an admission walks its input for a reserved key: once, in the
/// resolution. The accept and its preview take the resolution as their
/// proof and do not walk again. A caller that first asks whether the
/// runtime must be started for an input resolves once for that question, so
/// an input that is asked about and then admitted is walked twice.
///
/// The count is read from a counter the crate has only with its
/// `test-support` feature, so the row is built only with it.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn an_admission_walks_its_input_once_and_once_more_when_the_runtime_is_asked_first() {
    for backend in backends() {
        let store = (backend.open)();
        let (machine, session_id, _runtime_id) = machine_with_a_session(&store).await;

        let admitted = external_event(json!({ "query": "x" }), None);
        let admitted_id = admitted.id().clone();
        assert_eq!(
            meerkat_runtime::test_reserved_json_key_walks(&admitted_id),
            0
        );
        let outcome = machine
            .accept_input_without_wake(&session_id, admitted)
            .await
            .unwrap_or_else(|error| panic!("{}: the event is admitted: {error}", backend.name));
        assert!(outcome.is_accepted(), "{}: {outcome:?}", backend.name);
        assert_eq!(
            meerkat_runtime::test_reserved_json_key_walks(&admitted_id),
            1,
            "{}: one walk for an admission",
            backend.name
        );

        let asked = external_event(json!({ "query": "y" }), None);
        let asked_id = asked.id().clone();
        machine
            .input_requires_active_pre_admission_without_wake(&session_id, &asked)
            .await
            .unwrap_or_else(|error| panic!("{}: the question is answered: {error}", backend.name));
        assert_eq!(
            meerkat_runtime::test_reserved_json_key_walks(&asked_id),
            1,
            "{}: the question resolves once",
            backend.name
        );
        let outcome = machine
            .accept_input_without_wake(&session_id, asked)
            .await
            .unwrap_or_else(|error| panic!("{}: the event is admitted: {error}", backend.name));
        assert!(outcome.is_accepted(), "{}: {outcome:?}", backend.name);
        assert_eq!(
            meerkat_runtime::test_reserved_json_key_walks(&asked_id),
            2,
            "{}: asked about and then admitted: two walks",
            backend.name
        );

        // A refused input is walked once too: the walk is what refuses it.
        let refused = external_event(
            json!({ "query": "private-notes", "$serde_json::private::RawValue": "{}" }),
            None,
        );
        let refused_id = refused.id().clone();
        assert_refused_for_a_reserved_key(
            machine
                .accept_input_without_wake(&session_id, refused)
                .await,
            backend.name,
        );
        assert_eq!(
            meerkat_runtime::test_reserved_json_key_walks(&refused_id),
            1,
            "{}: one walk for a refused input",
            backend.name
        );
    }
}

/// A prompt whose content holds structured data built from `json` as it
/// stands, as a host in process can build it.
fn prompt_with_structured_data(json: &str) -> Input {
    let data = serde_json::value::RawValue::from_string(json.to_string())
        .expect("the text is taken as raw JSON");
    Input::Prompt(PromptInput {
        injected_context: Vec::new(),
        header: header(InputOrigin::Operator, None),
        content: meerkat_core::types::ContentInput::Blocks(vec![
            meerkat_core::types::ContentBlock::Text {
                text: "see the data".to_string(),
            },
            meerkat_core::types::ContentBlock::Structured { data },
        ]),
        typed_turn_appends: Vec::new(),
        turn_metadata: None,
    })
}

/// An input that cannot be written as JSON is refused when it is admitted,
/// and nothing is stored for it: no store could keep it, nor the turn it
/// would start. Structured content in which the JSON layer's own key for
/// raw values stands behind another key is such content (written in its
/// canonical form, the key comes first, and the layer refuses the text), and
/// so is structured content nested deeper than the layer reads a value.
/// Structured content that is written and read back as it is, is admitted.
#[tokio::test]
async fn an_input_with_a_reserved_key_in_content_that_cannot_be_written_is_refused() {
    let nested = format!("{}{}", "[".repeat(200), "]".repeat(200));
    for backend in backends() {
        let store = (backend.open)();
        let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

        for (what, json) in [
            (
                "the key behind another key",
                r#"{"path":"private-notes","$serde_json::private::RawValue":1}"#,
            ),
            (
                "the key behind another key at depth",
                r#"{"rows":[1,{"path":"private-notes","$serde_json::private::RawValue":"x"}]}"#,
            ),
            ("arrays nested 200 deep", nested.as_str()),
        ] {
            let input = prompt_with_structured_data(json);
            assert!(
                serde_json::to_vec(&input).is_err(),
                "{}: {what}: the input cannot be written",
                backend.name
            );
            match machine.accept_input_without_wake(&session_id, input).await {
                Err(RuntimeDriverError::ValidationFailed { reason }) => {
                    assert!(
                        reason.contains("cannot be written as JSON"),
                        "{}: {what}: {reason}",
                        backend.name
                    );
                    assert!(
                        !reason.contains("private-notes") && !reason.contains("RawValue"),
                        "{}: {what}: the refusal holds nothing of the input: {reason}",
                        backend.name
                    );
                }
                other => panic!(
                    "{}: {what}: refused as a validation failure, got {other:?}",
                    backend.name
                ),
            }
            assert!(
                stored_rows(&store, &runtime_id).await.is_empty(),
                "{}: {what}: nothing is stored for the refused input",
                backend.name
            );
        }

        let outcome = machine
            .accept_input_without_wake(
                &session_id,
                prompt_with_structured_data(r#"{"path":"notes","rows":[1,2]}"#),
            )
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: structured content that is written is admitted: {error}",
                    backend.name
                )
            });
        assert!(outcome.is_accepted(), "{}: {outcome:?}", backend.name);
    }
}

/// The deepest nesting of arrays and objects that is taken.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// A value whose arrays and objects nest `depth` deep: an object that holds
/// arrays.
fn value_nested(depth: usize) -> Value {
    let mut value = json!(1);
    for _ in 1..depth {
        value = Value::Array(vec![value]);
    }
    json!({ "rows": value })
}

/// How deep the arrays and objects of JSON text nest.
fn nesting_of(text: &[u8]) -> usize {
    let mut depth = 0_usize;
    let mut deepest = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in text {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// How deep `input` nests as it is written.
fn written_nesting(input: &Input) -> usize {
    nesting_of(&serde_json::to_vec(input).expect("the input is written"))
}

fn event_carrying(value: Value) -> Input {
    external_event(value, None)
}

fn prompt_carrying(value: Value) -> Input {
    prompt_with_structured_data(&value.to_string())
}

/// The kinds of input that carry a free value from outside, each built
/// around that value: an event's payload, a peer request's params, a
/// terminal peer response's result, and a prompt's structured content.
fn kinds_of_input() -> Vec<(&'static str, fn(Value) -> Input)> {
    vec![
        ("an event's payload", event_carrying as fn(Value) -> Input),
        ("a peer request's params", peer_request),
        ("a terminal peer response's result", terminal_peer_response),
        ("a prompt's structured content", prompt_carrying),
    ]
}

/// An input built by `build` whose written form nests exactly `depth` deep.
/// Where the free value stands inside the written input is measured, not
/// assumed: the admission walks the input as it is written.
fn input_nested(what: &str, build: fn(Value) -> Input, depth: usize) -> Input {
    let probe = 40;
    let around = written_nesting(&build(value_nested(probe))) - probe;
    let input = build(value_nested(depth - around));
    assert_eq!(
        written_nesting(&input),
        depth,
        "{what}: the written input nests {depth} deep"
    );
    input
}

/// An input whose written form nests to the bound is admitted, whatever
/// carries the nesting, and the row a store writes for it reads back: after
/// a restart the session registers, still holds each input, and takes
/// another. An input nested near the depth the JSON layer reads was
/// admitted before, its row could not be read back, and after a restart the
/// session did not register.
#[tokio::test]
async fn an_input_nested_to_the_bound_is_admitted_and_its_row_reads_back_after_a_restart() {
    for backend in backends() {
        let store = (backend.open)();
        let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

        let mut admitted = Vec::new();
        for (what, build) in kinds_of_input() {
            // A response is admitted only to a request that waits for it,
            // and none does here: the row for it is the refusal below.
            if what == "a terminal peer response's result" {
                continue;
            }
            let input = input_nested(what, build, NESTING_BOUND);
            let id = input.id().clone();
            let outcome = machine
                .accept_input_without_wake(&session_id, input)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "{}: {what} nested to the bound is admitted: {error}",
                        backend.name
                    )
                });
            assert!(
                outcome.is_accepted(),
                "{}: {what}: {outcome:?}",
                backend.name
            );
            admitted.push(id);
        }
        let rows = stored_rows(&store, &runtime_id).await;
        assert_eq!(rows.len(), admitted.len(), "{}", backend.name);
        assert!(
            rows.iter()
                .all(|row| matches!(row, InputStateRow::Decoded(_))),
            "{}: every stored row reads back",
            backend.name
        );

        drop(machine);
        drop(store);
        let store = (backend.open)();
        let machine =
            MeerkatMachine::persistent(Arc::clone(&store), blobs()).expect("a persistent machine");
        machine
            .register_session(session_id.clone())
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: the session registers after a restart: {error}",
                    backend.name
                )
            });
        let active = machine
            .list_active_inputs(&session_id)
            .await
            .expect("the active inputs");
        for id in &admitted {
            assert!(
                active.contains(id),
                "{}: an admitted input is still held after the restart",
                backend.name
            );
        }
        let outcome = machine
            .accept_input_without_wake(&session_id, prompt("after the restart"))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: an input after the restart is admitted: {error}",
                    backend.name
                )
            });
        assert!(outcome.is_accepted(), "{}: {outcome:?}", backend.name);
        assert!(
            stored_rows(&store, &runtime_id)
                .await
                .iter()
                .all(|row| matches!(row, InputStateRow::Decoded(_))),
            "{}: every stored row reads back after the restart",
            backend.name
        );
    }
}

/// An input whose written form nests deeper than the bound is refused when
/// it is admitted, whatever carries the nesting: one level past the bound,
/// and at the depths around what the JSON layer reads. The refusal is a
/// validation failure that names the bound; nothing is stored or queued;
/// and the session takes its next input and registers after a restart.
#[tokio::test]
async fn an_input_nested_past_the_bound_is_refused_and_nothing_is_stored() {
    for backend in backends() {
        let store = (backend.open)();
        let (machine, session_id, runtime_id) = machine_with_a_session(&store).await;

        for depth in [NESTING_BOUND + 1, 126, 127, 128] {
            for (what, build) in kinds_of_input() {
                let case = format!("{}: {what} nested {depth} deep", backend.name);
                let input = input_nested(what, build, depth);
                match machine.accept_input_without_wake(&session_id, input).await {
                    Err(RuntimeDriverError::ValidationFailed { reason }) => {
                        assert!(
                            reason.contains(&format!(
                                "arrays and objects nested more than {NESTING_BOUND} deep"
                            )),
                            "{case}: the refusal names the bound: {reason}"
                        );
                        assert!(
                            !reason.contains("[["),
                            "{case}: the refusal holds nothing of the input: {reason}"
                        );
                    }
                    other => panic!("{case}: refused as a validation failure, got {other:?}"),
                }
                assert!(
                    stored_rows(&store, &runtime_id).await.is_empty(),
                    "{case}: no input row is stored"
                );
                assert!(
                    machine
                        .list_active_inputs(&session_id)
                        .await
                        .expect("the active inputs")
                        .is_empty(),
                    "{case}: nothing is queued"
                );
            }
        }

        let next = prompt("the next message");
        let next_id = next.id().clone();
        let outcome = machine
            .accept_input_without_wake(&session_id, next)
            .await
            .unwrap_or_else(|error| {
                panic!("{}: the next input is admitted: {error}", backend.name)
            });
        assert!(outcome.is_accepted(), "{}: {outcome:?}", backend.name);
        drop(machine);
        drop(store);
        let store = (backend.open)();
        let machine =
            MeerkatMachine::persistent(Arc::clone(&store), blobs()).expect("a persistent machine");
        machine
            .register_session(session_id.clone())
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{}: the session registers after a restart: {error}",
                    backend.name
                )
            });
        assert_eq!(
            machine
                .list_active_inputs(&session_id)
                .await
                .expect("the active inputs"),
            vec![next_id],
            "{}: the admitted input is still queued after the restart",
            backend.name
        );
    }
}
