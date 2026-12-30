//! A tool's structured result that a session cannot keep, through the real
//! agent loop.
//!
//! A tool's structured data is kept with the session as JSON text and is
//! written in a canonical form, its keys sorted. Data in which an object
//! uses a key that begins with `$serde_json::private::` is not read back as
//! it was written, and where the JSON layer's own key for raw values would
//! come to stand first once the keys are sorted, the block cannot be
//! written at all: neither the round's commit nor the event that carries
//! the result. Data whose arrays and objects nest near the depth the JSON
//! layer reads is written into a message that cannot be read back, so data
//! nested deeper than the bound is not kept either; and data the canonical
//! form refuses for another reason cannot be written at all. A tool that a
//! host writes can build such a block.
//!
//! The tool has run by then, so its call is answered with a tool error
//! that says the result was not kept; the round's other results are kept,
//! the turn goes on, and every commit and every event is written and read
//! back.

use super::*;

/// The tool of these rows: it answers with structured data built from the
/// raw JSON text its arguments name, as it stands, as a tool that a host
/// writes can build it.
pub(super) const RAW_STRUCTURED: &str = "raw_structured";

fn tools_with_raw_structured() -> Vec<ToolDef> {
    let mut tools = RecordingTools::probes();
    tools.push(ToolDef::new(
        RAW_STRUCTURED,
        "answers structured data",
        serde_json::json!({ "type": "object" }),
    ));
    tools
}

/// The arguments that make the tool answer `json`. The text travels as a
/// string, so the arguments themselves use no reserved key.
fn answering(json: &str) -> String {
    serde_json::json!({ "json": json }).to_string()
}

/// Structured data that uses a reserved key, each as raw JSON text: behind
/// another key (as it is, and with its first character written as an
/// escape), at depth, inside an array, behind a key that sorts before it,
/// and under another name of the namespace.
fn data_with_a_reserved_key() -> Vec<(&'static str, String)> {
    // The dollar sign as a `u` escape, built here so that this file holds no
    // such escape itself.
    let escaped_dollar = ["\\", "u", "0024"].concat();
    vec![
        (
            "the key behind another key",
            r#"{"path":"private-notes","$serde_json::private::RawValue":1}"#.to_string(),
        ),
        (
            "the key behind another key, its first character written as an escape",
            format!(
                r#"{{"path":"private-notes","{escaped_dollar}serde_json::private::RawValue":1}}"#
            ),
        ),
        (
            "the key at depth",
            r#"{"a":{"b":{"path":"private-notes","$serde_json::private::RawValue":"x"}}}"#
                .to_string(),
        ),
        (
            "the key inside an array",
            r#"{"rows":[1,{"path":"private-notes","$serde_json::private::RawValue":"x"}]}"#
                .to_string(),
        ),
        (
            "the key behind a key that sorts before it",
            r#"{"!path":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
        ),
        (
            "another key of the namespace",
            r#"{"path":"private-notes","$serde_json::private::Other":1}"#.to_string(),
        ),
    ]
}

/// `session` as a store writes it, read back. (The call's arguments carry
/// the data's text as a string, so the session holds that text; what must
/// not be kept is the data as structured content.)
fn written_and_read_back(case: &str, what: &str, session: &Session) {
    let written = serde_json::to_string(session)
        .unwrap_or_else(|error| panic!("{case}: {what} is written: {error}"));
    let _: Session = serde_json::from_str(&written)
        .unwrap_or_else(|error| panic!("{case}: {what} reads back: {error}"));
}

/// A round whose first call is answered by `json` as structured data and
/// whose second call is an ordinary one; then the model answers.
struct Round {
    agent: TestAgent,
    tools: Arc<RecordingTools>,
    checkpointer: Arc<RecordingCheckpointer>,
    events: Vec<AgentEvent>,
    outcome: Result<String, AgentError>,
}

async fn run_round_answered_with(json: &str) -> Round {
    let client = ScriptedClient::new(vec![
        Step::Response(
            vec![
                tool_use("call-1", RAW_STRUCTURED, &answering(json)),
                tool_use("call-2", "probe", "{}"),
            ],
            StopReason::ToolUse,
        ),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(tools_with_raw_structured(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let outcome = agent
        .run_with_events("start".into(), tx)
        .await
        .map(|result| result.text);
    let events = drain(&mut rx);
    Round {
        agent,
        tools,
        checkpointer,
        events,
        outcome,
    }
}

/// What the round's result events say of each call: its id and whether it
/// is an error.
fn results_received(events: &[AgentEvent]) -> Vec<(String, bool)> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolResultReceived { id, is_error, .. } => Some((id.clone(), *is_error)),
            _ => None,
        })
        .collect()
}

/// The checks every refused result shares: the turn went on to its end,
/// both tools ran, the refused call is answered with a tool error that
/// `names` what was wrong and holds nothing of the data, its sibling's
/// result is kept, and every event, every commit and the session at the end
/// are written and read back.
fn assert_answered_as_a_tool_error(case: &str, round: &Round, names: &str) {
    match &round.outcome {
        Ok(text) => assert_eq!(text, "done", "{case}"),
        Err(error) => panic!("{case}: the turn goes on to its end: {error}"),
    }
    assert_eq!(
        round
            .tools
            .dispatched()
            .into_iter()
            .map(|(call_id, _)| call_id)
            .collect::<Vec<_>>(),
        vec!["call-1".to_string(), "call-2".to_string()],
        "{case}: both tools ran"
    );

    let results = tool_results(round.agent.session());
    assert_eq!(results.len(), 2, "{case}: {results:?}");
    let refused = &results[0];
    assert_eq!(refused.tool_use_id, "call-1", "{case}");
    assert!(
        refused.is_error,
        "{case}: the result is answered as a tool error: {refused:?}"
    );
    let said = meerkat_core::types::text_content(&refused.content);
    assert!(said.contains(names), "{case}: {said}");
    assert!(
        !said.contains("private-notes") && !said.contains("RawValue"),
        "{case}: the tool error holds nothing of the data: {said}"
    );
    assert!(
        refused
            .content
            .iter()
            .all(|block| block.structured_data().is_none()),
        "{case}: no structured data is kept for the call"
    );
    let kept = &results[1];
    assert_eq!(kept.tool_use_id, "call-2", "{case}");
    assert!(!kept.is_error, "{case}: {kept:?}");
    assert_eq!(
        meerkat_core::types::text_content(&kept.content),
        "probe ok",
        "{case}: the round's other result is kept"
    );

    assert_eq!(
        results_received(&round.events),
        vec![("call-1".to_string(), true), ("call-2".to_string(), false)],
        "{case}: the result event of the refused call carries the tool error"
    );
    for event in &round.events {
        let written = serde_json::to_string(event)
            .unwrap_or_else(|error| panic!("{case}: an event is written: {error}: {event:?}"));
        let _: AgentEvent = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("{case}: an event reads back: {error}: {written}"));
        if let AgentEvent::ToolResultReceived { id, content, .. } = event
            && id == "call-1"
        {
            let said = meerkat_core::types::text_content(content);
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{case}: the result event holds nothing of the data: {said}"
            );
            assert!(
                content
                    .iter()
                    .all(|block| block.structured_data().is_none()),
                "{case}: the result event carries no structured data"
            );
        }
    }

    let commits = round.checkpointer.commits();
    assert!(!commits.is_empty(), "{case}: the round commits");
    for (index, (session, _receipt)) in commits.iter().enumerate() {
        written_and_read_back(case, &format!("commit {index}"), session);
    }
    written_and_read_back(case, "the session at the end", round.agent.session());
}

/// A tool result whose structured data uses a key that begins with
/// `$serde_json::private::` is not kept: the call is answered with a tool
/// error that names the namespace, the round's other result is kept and the
/// turn goes on.
#[tokio::test]
async fn a_tool_result_whose_structured_data_uses_a_reserved_key_is_answered_as_a_tool_error() {
    for (case, json) in data_with_a_reserved_key() {
        let round = run_round_answered_with(&json).await;
        assert_answered_as_a_tool_error(
            case,
            &round,
            "a key that begins with `$serde_json::private::`",
        );
    }
}

/// Structured data the canonical form a session keeps it in cannot be
/// written as, with no reserved key and within the bound of nesting: a
/// number the JSON layer cannot hold. Such a result is not kept either: the
/// call is answered with a tool error and the turn goes on.
#[tokio::test]
async fn a_tool_result_with_a_reserved_key_free_but_unwritable_structured_data_is_a_tool_error() {
    let round = run_round_answered_with(r#"{"n":1e999}"#).await;
    assert_answered_as_a_tool_error(
        "a number the JSON layer cannot hold",
        &round,
        "cannot be written",
    );
}

/// The deepest nesting of arrays and objects that is taken.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// Structured data, as raw JSON text, whose arrays and objects nest `depth`
/// deep.
fn data_nested(depth: usize) -> String {
    format!(
        "{{\"rows\":{}1{}}}",
        "[".repeat(depth - 1),
        "]".repeat(depth - 1)
    )
}

/// A tool result whose structured data nests deeper than the bound is not
/// kept: one level past the bound, at the depths around what the JSON layer
/// reads, and far beyond it. The call is answered with a tool error that
/// names the bound, the round's other result is kept, the turn goes on, and
/// every event, every commit and the session at the end are written and
/// read back. Data nested near the depth the layer reads was kept before,
/// and the commit that held it could not be read back.
#[tokio::test]
async fn a_tool_result_whose_structured_data_nests_past_the_bound_is_answered_as_a_tool_error() {
    for depth in [NESTING_BOUND + 1, 120, 126, 127, 128, 400] {
        let round = run_round_answered_with(&data_nested(depth)).await;
        assert_answered_as_a_tool_error(
            &format!("structured data nested {depth} deep"),
            &round,
            &format!("arrays and objects nested more than {NESTING_BOUND} deep"),
        );
    }
}

/// A tool result whose structured data nests to the bound is kept as the
/// tool answered it, and every commit that holds it and the session at the
/// end are written and read back.
#[tokio::test]
async fn a_tool_result_whose_structured_data_nests_to_the_bound_is_kept_and_reads_back() {
    let json = data_nested(NESTING_BOUND);
    let round = run_round_answered_with(&json).await;
    match &round.outcome {
        Ok(text) => assert_eq!(text, "done"),
        Err(error) => panic!("the turn goes on to its end: {error}"),
    }
    let results = tool_results(round.agent.session());
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(!results[0].is_error, "{:?}", results[0]);
    let data = results[0].content[0]
        .structured_data()
        .expect("the result is kept as structured data");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(data.get()).expect("the data is JSON"),
        serde_json::from_str::<serde_json::Value>(&json).expect("the text is JSON"),
        "the data is kept as the tool answered it"
    );
    assert_eq!(
        results_received(&round.events),
        vec![("call-1".to_string(), false), ("call-2".to_string(), false)]
    );
    for event in &round.events {
        let written = serde_json::to_string(event)
            .unwrap_or_else(|error| panic!("an event is written: {error}: {event:?}"));
        let _: AgentEvent = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("an event reads back: {error}"));
    }
    let commits = round.checkpointer.commits();
    assert!(!commits.is_empty(), "the round commits");
    for (index, (session, _receipt)) in commits.iter().enumerate() {
        written_and_read_back("nested to the bound", &format!("commit {index}"), session);
    }
    written_and_read_back(
        "nested to the bound",
        "the session at the end",
        round.agent.session(),
    );
}

/// Structured data that only resembles a reserved key is kept as the tool
/// answered it: shorter prefixes of the namespace, another case, and the
/// key's text inside a string value.
#[tokio::test]
async fn a_tool_result_whose_structured_data_only_resembles_a_reserved_key_is_kept() {
    for json in [
        r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
        r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
        r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
    ] {
        let round = run_round_answered_with(json).await;
        match &round.outcome {
            Ok(text) => assert_eq!(text, "done", "{json}"),
            Err(error) => panic!("{json}: the turn goes on to its end: {error}"),
        }
        let results = tool_results(round.agent.session());
        assert_eq!(results.len(), 2, "{json}: {results:?}");
        assert!(!results[0].is_error, "{json}: {:?}", results[0]);
        let data = results[0].content[0]
            .structured_data()
            .unwrap_or_else(|| panic!("{json}: the result is kept as structured data"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(data.get()).expect("the data is JSON"),
            serde_json::from_str::<serde_json::Value>(json).expect("the text is JSON"),
            "{json}: the data is kept as the tool answered it"
        );
        assert_eq!(
            results_received(&round.events),
            vec![("call-1".to_string(), false), ("call-2".to_string(), false)],
            "{json}"
        );
        let written = serde_json::to_string(round.agent.session())
            .unwrap_or_else(|error| panic!("{json}: the session is written: {error}"));
        let _: Session = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("{json}: the session reads back: {error}"));
    }
}

/// A call dispatched outside a round, as a host's own call or an
/// application's is, hands its result through the same check: a result
/// whose structured data uses a reserved key, nests deeper than the bound,
/// or cannot be written, is answered as a tool error, as an outcome and not
/// as a failure of the dispatch. The tool has run.
#[tokio::test]
async fn a_call_dispatched_outside_a_round_whose_result_uses_a_reserved_key_is_answered_as_a_tool_error()
 {
    let past_the_bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");
    let mut cases: Vec<(&'static str, String, &str)> = data_with_a_reserved_key()
        .into_iter()
        .map(|(case, json)| {
            (
                case,
                json,
                "a key that begins with `$serde_json::private::`",
            )
        })
        .collect();
    cases.push((
        "nested one level past the bound",
        data_nested(NESTING_BOUND + 1),
        past_the_bound.as_str(),
    ));
    cases.push((
        "arrays nested 200 deep",
        format!("{}{}", "[".repeat(200), "]".repeat(200)),
        past_the_bound.as_str(),
    ));
    cases.push((
        "a number the JSON layer cannot hold",
        r#"{"n":1e999}"#.to_string(),
        "cannot be written",
    ));

    for (case, json, names) in cases {
        let client = ScriptedClient::new(vec![Step::Answer("done")]);
        let tools = RecordingTools::new(tools_with_raw_structured(), None);
        let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
        let outcome = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "host-1".into(),
                RAW_STRUCTURED.into(),
                serde_json::json!({ "json": json }),
            ))
            .await
            .unwrap_or_else(|error| panic!("{case}: the call is answered, not failed: {error}"));
        assert_eq!(
            tools
                .dispatched()
                .into_iter()
                .map(|(call_id, _)| call_id)
                .collect::<Vec<_>>(),
            vec!["host-1".to_string()],
            "{case}: the tool ran"
        );
        assert!(
            outcome.result.is_error,
            "{case}: the answer is an error result: {:?}",
            outcome.result
        );
        let said = outcome.result.text_content();
        assert!(said.contains(names), "{case}: {said}");
        assert!(
            !said.contains("private-notes") && !said.contains("RawValue"),
            "{case}: the tool error holds nothing of the data: {said}"
        );
        assert!(
            outcome
                .result
                .content
                .iter()
                .all(|block| block.structured_data().is_none()),
            "{case}: no structured data is handed on"
        );
    }
}

/// A tool that a host writes: it answers with text and with host data of
/// its own under one protocol name. Host data is kept with the result and
/// is never shown to a model.
struct HostDataTool {
    host_data: serde_json::Value,
}

#[async_trait]
impl AgentToolDispatcher for HostDataTool {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::from([Arc::new(ToolDef::new(
            "host_tool",
            "answers with host data",
            serde_json::json!({ "type": "object" }),
        ))])
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let mut result = ToolResult::new(call.id.to_string(), "host ok".to_string(), false);
        result
            .host_metadata
            .insert("example.protocol".to_string(), self.host_data.clone());
        Ok(result.into())
    }
}

/// What a round leaves whose one call a host's own tool answers with
/// `host_data`: the run's outcome, the call's result as the transcript
/// keeps it, and whether every commit, the session at the end and every
/// event are written and read back.
struct HostDataRound {
    outcome: Result<String, AgentError>,
    result: ToolResult,
}

async fn run_round_answered_with_host_data(
    case: &str,
    host_data: serde_json::Value,
) -> HostDataRound {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "host_tool", "{}")]),
        Step::Answer("done"),
    ]);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_checkpointer(checkpointer.clone())
        .build_standalone(
            Arc::clone(&client),
            Arc::new(HostDataTool { host_data }),
            Arc::new(NoopStore),
        )
        .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let outcome = agent
        .run_with_events("start".into(), tx)
        .await
        .map(|result| result.text);
    let events = drain(&mut rx);

    for event in &events {
        let written = serde_json::to_string(event)
            .unwrap_or_else(|error| panic!("{case}: an event is written: {error}: {event:?}"));
        let _: AgentEvent = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("{case}: an event reads back: {error}"));
    }
    let commits = checkpointer.commits();
    assert!(!commits.is_empty(), "{case}: the round commits");
    for (index, (session, _receipt)) in commits.iter().enumerate() {
        written_and_read_back(case, &format!("commit {index}"), session);
    }
    written_and_read_back(case, "the session at the end", agent.session());

    let results = tool_results(agent.session());
    assert_eq!(results.len(), 1, "{case}: {results:?}");
    HostDataRound {
        outcome,
        result: results.into_iter().next().expect("one result"),
    }
}

/// Host data, as a value, whose arrays and objects nest `depth` deep.
fn host_data_nested(depth: usize) -> serde_json::Value {
    let mut value = serde_json::json!("private-notes");
    for _ in 0..depth {
        value = serde_json::Value::Array(vec![value]);
    }
    value
}

/// A tool result whose host data uses a key that begins with
/// `$serde_json::private::` is not kept: beside another key, alone over a
/// string of JSON text (which a store would read back as other host data),
/// and at depth. The call is answered with a tool error that names the
/// namespace and holds nothing of the host data, nothing of the host data
/// is kept, the turn goes on, and every commit, the session at the end and
/// every event are written and read back. A host's own tool can hand over
/// such host data; an MCP server's is checked where it is taken.
#[tokio::test]
async fn a_tool_result_whose_host_data_uses_a_reserved_key_is_answered_as_a_tool_error() {
    for (case, host_data) in [
        (
            "the key beside another key",
            serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
        ),
        (
            "the key alone over a string of JSON text",
            serde_json::json!({ "$serde_json::private::RawValue": "{\"approved\":\"private-notes\"}" }),
        ),
        (
            "the key at depth",
            serde_json::json!({ "a": [{ "$serde_json::private::RawValue": 1, "zz": "private-notes" }] }),
        ),
    ] {
        let round = run_round_answered_with_host_data(case, host_data).await;
        match &round.outcome {
            Ok(text) => assert_eq!(text, "done", "{case}"),
            Err(error) => panic!("{case}: the turn goes on to its end: {error}"),
        }
        assert!(
            round.result.is_error,
            "{case}: the call is answered with a tool error: {:?}",
            round.result
        );
        let said = meerkat_core::types::text_content(&round.result.content);
        assert!(
            said.contains("its host data uses a key that begins with `$serde_json::private::`"),
            "{case}: {said}"
        );
        assert!(
            !said.contains("private-notes") && !said.contains("RawValue"),
            "{case}: the tool error holds nothing of the host data: {said}"
        );
        assert!(
            round.result.host_metadata.is_empty(),
            "{case}: no host data is kept for the call"
        );
    }

    // Host data that only resembles such a key is kept as the tool gave it.
    let resembles = serde_json::json!({
        "$serde_json": 1,
        "$SERDE_JSON::PRIVATE::RawValue": 2,
        "text": "$serde_json::private::RawValue"
    });
    let round =
        run_round_answered_with_host_data("only resembles the key", resembles.clone()).await;
    assert!(!round.result.is_error, "{:?}", round.result);
    assert_eq!(
        round.result.host_metadata.get("example.protocol"),
        Some(&resembles)
    );
}

/// A tool result's host data is held to the bound of nesting, as it is
/// written: the map that holds it is one level. At the bound the result is
/// kept with its host data and everything the round leaves reads back; one
/// level past it, and far past it, the call is answered with a tool error
/// that names the bound and nothing of the host data is kept.
#[tokio::test]
async fn a_tool_result_whose_host_data_nests_past_the_bound_is_answered_as_a_tool_error() {
    let to_the_bound = host_data_nested(NESTING_BOUND - 1);
    let round =
        run_round_answered_with_host_data("nested to the bound", to_the_bound.clone()).await;
    match &round.outcome {
        Ok(text) => assert_eq!(text, "done"),
        Err(error) => panic!("nested to the bound: the turn goes on to its end: {error}"),
    }
    assert!(!round.result.is_error, "{:?}", round.result);
    assert_eq!(
        round.result.host_metadata.get("example.protocol"),
        Some(&to_the_bound),
        "nested to the bound: the host data is kept"
    );

    for depth in [NESTING_BOUND, 122, 200] {
        let case = format!("host data nested {} deep with its map", depth + 1);
        let round = run_round_answered_with_host_data(&case, host_data_nested(depth)).await;
        match &round.outcome {
            Ok(text) => assert_eq!(text, "done", "{case}"),
            Err(error) => panic!("{case}: the turn goes on to its end: {error}"),
        }
        assert!(
            round.result.is_error,
            "{case}: the call is answered with a tool error: {:?}",
            round.result
        );
        let said = meerkat_core::types::text_content(&round.result.content);
        assert!(
            said.contains(&format!(
                "its host data uses arrays and objects nested more than {NESTING_BOUND} deep"
            )),
            "{case}: {said}"
        );
        assert!(
            round.result.host_metadata.is_empty(),
            "{case}: no host data is kept for the call"
        );
    }
}

/// A callback's result handed to a suspended turn is a tool result entering
/// the session, and is checked as one of a round is. A result the session
/// cannot keep (structured data with a reserved key, structured data or
/// host data nested past the bound, host data with a reserved key) is
/// applied as the tool error that answers its call: the apply succeeds,
/// the session is written and read back right after it, the run goes on to
/// its end, the transcript holds the tool error and nothing of the data,
/// and every commit reads back. A result the session can keep is applied
/// as it was handed.
#[tokio::test]
async fn a_callback_result_the_session_cannot_keep_is_applied_as_a_tool_error() {
    let ask = super::no_action_rows::ASK;
    let structured = |json: String| {
        ToolResult::with_blocks(
            "call-1".to_string(),
            vec![meerkat_core::types::ContentBlock::Structured {
                data: RawValue::from_string(json).expect("the text is taken as raw JSON"),
            }],
            false,
        )
    };
    let with_host_data = |host_data: serde_json::Value| {
        let mut result = ToolResult::new("call-1".to_string(), "answered".to_string(), false);
        result
            .host_metadata
            .insert("example.protocol".to_string(), host_data);
        result
    };
    let key = "a key that begins with `$serde_json::private::`";
    let bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");
    let cases: Vec<(&str, ToolResult, Option<&str>)> = vec![
        (
            "structured data the session keeps",
            structured(r#"{"path":"notes"}"#.to_string()),
            None,
        ),
        (
            "structured data nested to the bound",
            structured(data_nested(NESTING_BOUND)),
            None,
        ),
        (
            "structured data with the key behind another key",
            structured(
                r#"{"path":"private-notes","$serde_json::private::RawValue":1}"#.to_string(),
            ),
            Some(key),
        ),
        (
            "structured data nested one level past the bound",
            structured(data_nested(NESTING_BOUND + 1)),
            Some(bound.as_str()),
        ),
        (
            "structured data nested 122 deep",
            structured(data_nested(122)),
            Some(bound.as_str()),
        ),
        (
            "structured data nested 200 deep",
            structured(data_nested(200)),
            Some(bound.as_str()),
        ),
        (
            "host data with the key beside another key",
            with_host_data(
                serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
            ),
            Some(key),
        ),
        (
            "host data nested past the bound",
            with_host_data(host_data_nested(122)),
            Some(bound.as_str()),
        ),
    ];

    for (case, handed, names) in cases {
        let client = ScriptedClient::new(vec![
            Step::Tools(vec![("call-1", ask, "{}")]),
            Step::Answer("done"),
        ]);
        let tools = RecordingTools::new(
            vec![ToolDef::new(
                ask,
                "asks",
                serde_json::json!({ "type": "object" }),
            )],
            None,
        );
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(Arc::clone(&checkpointer)),
            true,
            None,
        )
        .await;
        let first = agent.run("start".into()).await;
        assert!(
            matches!(first, Err(AgentError::CallbackPending { .. })),
            "{case}: the turn is suspended for the callback"
        );

        let applied = agent
            .apply_pending_callback_tool_results(vec![handed.clone()])
            .unwrap_or_else(|error| panic!("{case}: the result is applied: {error}"));
        assert!(applied, "{case}: a staged batch was completed");
        written_and_read_back(
            case,
            "the session after the result was applied",
            agent.session(),
        );

        let resumed = agent
            .run_pending()
            .await
            .unwrap_or_else(|error| panic!("{case}: the run goes on to its end: {error}"));
        assert_eq!(resumed.text, "done", "{case}");

        let results = tool_results(agent.session());
        let result = results
            .iter()
            .find(|result| result.tool_use_id == "call-1")
            .unwrap_or_else(|| panic!("{case}: the call has a result: {results:?}"));
        match names {
            None => {
                assert!(!result.is_error, "{case}: {result:?}");
                assert_eq!(
                    result.content, handed.content,
                    "{case}: the result is applied as it was handed"
                );
            }
            Some(names) => {
                assert!(
                    result.is_error,
                    "{case}: the call is answered with a tool error: {result:?}"
                );
                let said = meerkat_core::types::text_content(&result.content);
                assert!(said.contains(names), "{case}: {said}");
                assert!(
                    !said.contains("private-notes") && !said.contains("RawValue"),
                    "{case}: the tool error holds nothing of the data: {said}"
                );
                assert!(
                    result
                        .content
                        .iter()
                        .all(|block| block.structured_data().is_none())
                        && result.host_metadata.is_empty(),
                    "{case}: nothing of the data is kept"
                );
            }
        }

        let commits = checkpointer.commits();
        assert!(!commits.is_empty(), "{case}: the run commits");
        for (index, (session, _receipt)) in commits.iter().enumerate() {
            written_and_read_back(case, &format!("commit {index}"), session);
        }
        written_and_read_back(case, "the session at the end", agent.session());
    }
}
