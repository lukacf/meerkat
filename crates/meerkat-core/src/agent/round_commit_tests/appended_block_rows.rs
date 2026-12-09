//! Assistant blocks that a tool appends to the transcript, through the real
//! agent loop.
//!
//! A tool can hand over assistant blocks beside its result, as a session
//! effect of its outcome: the image tool appends the images it made. Two
//! kinds of block hold a free value: provider tool content, and a tool use
//! block with its raw arguments. A block whose value uses a key the JSON
//! layer reserves for itself is not read back as it was written, and one
//! nested near the depth the JSON layer reads is written into a session
//! that cannot be read back. A tool use block whose arguments cannot be
//! written in the canonical form a session writes them in (a number the
//! JSON layer cannot hold as a value) makes a session that cannot be
//! written at all. A turn suspended for a callback keeps the
//! effects of its round in the session document until the callback is
//! answered.
//!
//! Such blocks are held to the check a tool's result is held to, where the
//! outcome enters: the blocks that call appends are dropped, the call is
//! answered with a tool error that says so, and everything the round leaves
//! is written and read back. Only a tool that a host writes can hand over
//! such a block.

use super::hook_denial_rows::unreadable_leavings;
use super::*;

const BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// The tool of these rows and the tool that waits for a callback.
const APPENDS: &str = "host_tool";
const ASKS: &str = "ask_user";

/// A tool that a host writes: beside its text it hands over assistant
/// blocks to append to the transcript, and, where a row gives it some, host
/// data of its own with its result. A second tool of the same host waits
/// for a callback, which suspends the turn.
struct AppendingTool {
    blocks: Vec<AssistantBlock>,
    host_data: Option<serde_json::Value>,
}

#[async_trait]
impl AgentToolDispatcher for AppendingTool {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::from([
            Arc::new(ToolDef::new(
                APPENDS,
                "answers and appends assistant blocks",
                serde_json::json!({ "type": "object" }),
            )),
            Arc::new(ToolDef::new(
                ASKS,
                "asks",
                serde_json::json!({ "type": "object" }),
            )),
        ])
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if call.name == ASKS {
            return Err(meerkat_core::ToolError::callback_pending(
                call.name,
                serde_json::json!({ "question": "approve?" }),
            ));
        }
        let mut result = ToolResult::new(call.id.to_string(), "host ok".to_string(), false);
        if let Some(host_data) = &self.host_data {
            result
                .host_metadata
                .insert("example.protocol".to_string(), host_data.clone());
        }
        Ok(meerkat_core::ToolDispatchOutcome::new(
            result,
            Vec::new(),
            vec![meerkat_core::SessionEffect::AppendAssistantBlocks {
                blocks: self.blocks.clone(),
            }],
        ))
    }
}

/// Provider tool content as a tool appends it.
fn appended_content(content: serde_json::Value) -> AssistantBlock {
    AssistantBlock::ServerToolContent {
        id: Some("srv_appended".to_string()),
        kind: meerkat_core::ServerToolKind::WebSearch,
        content,
        meta: None,
    }
}

/// A value whose arrays nest `depth` deep around a string.
fn arrays_nested(depth: usize) -> serde_json::Value {
    let mut value = serde_json::json!("private-notes");
    for _ in 0..depth {
        value = serde_json::Value::Array(vec![value]);
    }
    value
}

/// Arguments, as JSON text, that nest `depth` deep.
fn arguments_nested(depth: usize) -> String {
    format!(
        "{{\"a\":{}\"private-notes\"{}}}",
        "[".repeat(depth - 1),
        "]".repeat(depth - 1)
    )
}

/// The blocks these rows append, with what the tool error says of each
/// that is not kept: `None` for a block the session keeps.
fn appended_blocks() -> Vec<(String, AssistantBlock, Option<String>)> {
    let key = "a key that begins with `$serde_json::private::`".to_string();
    let nesting = format!("arrays and objects nested more than {BOUND} deep");
    let mut cases = Vec::new();
    for depth in [64, BOUND, BOUND + 1, 110, 119, 120, 122, 126, 200] {
        cases.push((
            format!("appended provider content nested {depth} deep"),
            appended_content(arrays_nested(depth)),
            (depth > BOUND).then(|| nesting.clone()),
        ));
    }
    cases.push((
        "appended provider content with the key beside another key".to_string(),
        appended_content(
            serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
        ),
        Some(key.clone()),
    ));
    cases.push((
        "appended provider content with the key alone over JSON text".to_string(),
        appended_content(
            serde_json::json!({ "$serde_json::private::RawValue": "{\"approved\":\"private-notes\"}" }),
        ),
        Some(key.clone()),
    ));
    for depth in [BOUND, BOUND + 1, 110, 119, 122, 126] {
        cases.push((
            format!("an appended tool use block whose arguments nest {depth} deep"),
            tool_use("appended-1", "probe", &arguments_nested(depth)),
            (depth > BOUND).then(|| nesting.clone()),
        ));
    }
    cases.push((
        "an appended tool use block whose arguments use the key behind another key".to_string(),
        tool_use(
            "appended-1",
            "probe",
            r#"{"path":"private-notes","$serde_json::private::RawValue":1}"#,
        ),
        Some(key),
    ));
    // Arguments are raw JSON text, and a session writes them in a canonical
    // form. A number that the JSON layer reads as text and cannot hold as a
    // value has no such form: the block could not be written.
    for (number, arguments) in [
        ("a float past the largest", r#"{"n":1e999}"#),
        ("a negative float past the largest", r#"{"n":-1E400}"#),
    ] {
        cases.push((
            format!("an appended tool use block whose arguments hold {number}"),
            tool_use("appended-1", "probe", arguments),
            Some("cannot be written".to_string()),
        ));
    }
    cases.push((
        "an appended text block".to_string(),
        AssistantBlock::Text {
            text: "appended text".to_string(),
            meta: None,
        },
        None,
    ));
    cases
}

/// An agent whose tools are the appending tool and the asking tool.
async fn agent_appending(
    client: &Arc<ScriptedClient>,
    block: AssistantBlock,
    checkpointer: &Arc<RecordingCheckpointer>,
) -> meerkat_core::Agent<ScriptedClient, AppendingTool, NoopStore> {
    agent_appending_with(client, block, None, checkpointer).await
}

/// [`agent_appending`] for a tool that also hands over `host_data` with its
/// result.
async fn agent_appending_with(
    client: &Arc<ScriptedClient>,
    block: AssistantBlock,
    host_data: Option<serde_json::Value>,
    checkpointer: &Arc<RecordingCheckpointer>,
) -> meerkat_core::Agent<ScriptedClient, AppendingTool, NoopStore> {
    AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_checkpointer(checkpointer.clone())
        .build_standalone(
            Arc::clone(client),
            Arc::new(AppendingTool {
                blocks: vec![block],
                host_data,
            }),
            Arc::new(NoopStore),
        )
        .await
}

/// What a round leaves whose one call the appending tool answers with
/// `block`, and then the model's answer: the run's outcome, the round's
/// results, the blocks of the transcript the tool appended, and what of the
/// round's leavings is not written and read back.
struct AppendedRound {
    outcome: Result<String, AgentError>,
    results: Vec<ToolResult>,
    appended: Vec<AssistantBlock>,
    faults: Vec<String>,
}

async fn round_appending(block: AssistantBlock) -> AppendedRound {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", APPENDS, "{}")]),
        Step::Answer("done"),
    ]);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = agent_appending(&client, block, &checkpointer).await;
    let (tx, mut rx) = mpsc::channel(1024);
    let outcome = agent
        .run_with_events("start".into(), tx)
        .await
        .map(|result| result.text);
    let events = drain(&mut rx);
    AppendedRound {
        outcome,
        results: tool_results(agent.session()),
        appended: appended_in(agent.session()),
        faults: unreadable_leavings(&checkpointer.commits(), agent.session(), &events),
    }
}

/// The blocks of the transcript that these rows' tool appended.
fn appended_in(session: &Session) -> Vec<AssistantBlock> {
    assistant_rows(session)
        .into_iter()
        .flat_map(|row| row.blocks.iter())
        .filter(|block| match block {
            AssistantBlock::ServerToolContent { id, .. } => id.as_deref() == Some("srv_appended"),
            AssistantBlock::ToolUse { id, .. } => id == "appended-1",
            AssistantBlock::Text { text, .. } => text == "appended text",
            _ => false,
        })
        .cloned()
        .collect()
}

/// What the tool error of a call whose blocks were not kept must say.
fn assert_says_the_blocks_were_not_kept(case: &str, said: &str, names: &str) {
    assert!(
        said.contains("was not kept") && said.contains("an assistant block it appends"),
        "{case}: the tool error says what was not kept: {said}"
    );
    assert!(said.contains(names), "{case}: {said}");
    assert!(
        !said.contains("private-notes") && !said.contains("RawValue"),
        "{case}: the tool error holds nothing of the block: {said}"
    );
}

/// A round whose one call a host's own tool answers with a block to append.
/// A block the session keeps is appended behind the round's results as the
/// tool handed it over. A block whose free value uses a reserved key, or
/// nests deeper than the bound, and a tool use block whose arguments cannot
/// be written as a session writes them, is not appended: the call is
/// answered with a tool error that names the fault and holds nothing of the
/// block. Either way the turn goes on to its end, and every commit, the
/// session at the end, every message and every event are written and read
/// back.
#[tokio::test]
async fn assistant_blocks_a_tool_appends_are_held_to_the_check_where_its_outcome_enters() {
    // First, of every case: is everything the round leaves written and
    // read back.
    let mut unreadable = Vec::new();
    for (case, block, _) in appended_blocks() {
        let round = round_appending(block).await;
        if !round.faults.is_empty() {
            unreadable.push(format!("{case}: {}", round.faults.join(" ;; ")));
        }
    }
    assert!(
        unreadable.is_empty(),
        "everything a round leaves is written and read back, whatever the block holds:\n{}",
        unreadable.join("\n")
    );

    for (case, block, names) in appended_blocks() {
        let round = round_appending(block.clone()).await;
        match &round.outcome {
            Ok(text) => assert_eq!(text, "done", "{case}"),
            Err(error) => panic!("{case}: the turn goes on to its end: {error}"),
        }

        assert_eq!(round.results.len(), 1, "{case}: {:?}", round.results);
        let said = meerkat_core::types::text_content(&round.results[0].content);
        match names {
            None => {
                assert!(!round.results[0].is_error, "{case}: {:?}", round.results[0]);
                assert_eq!(said, "host ok", "{case}");
                assert_eq!(
                    round.appended,
                    vec![block],
                    "{case}: the block is appended as the tool handed it over"
                );
            }
            Some(names) => {
                assert!(
                    round.results[0].is_error,
                    "{case}: the call is answered with a tool error: {:?}",
                    round.results[0]
                );
                assert_says_the_blocks_were_not_kept(&case, &said, &names);
                assert_eq!(
                    round.appended,
                    Vec::new(),
                    "{case}: nothing of the block is appended"
                );
            }
        }
    }
}

/// A call dispatched outside a round hands its outcome through the same
/// check: with a block the session cannot keep, the outcome's result is the
/// tool error and the outcome carries no block to append. A block the
/// session keeps is handed on with the tool's result.
#[tokio::test]
async fn a_call_outside_a_round_hands_on_no_appended_block_the_session_cannot_keep() {
    for (case, block, names) in appended_blocks() {
        let client = ScriptedClient::new(vec![Step::Answer("done")]);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = agent_appending(&client, block.clone(), &checkpointer).await;
        let outcome = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "host-1".into(),
                APPENDS.into(),
                serde_json::json!({}),
            ))
            .await
            .unwrap_or_else(|error| panic!("{case}: the call is answered, not failed: {error}"));
        let appended: Vec<&AssistantBlock> = outcome
            .session_effects
            .iter()
            .filter_map(|effect| match effect {
                meerkat_core::SessionEffect::AppendAssistantBlocks { blocks } => Some(blocks),
                _ => None,
            })
            .flatten()
            .collect();
        let said = outcome.result.text_content();
        match names {
            None => {
                assert!(!outcome.result.is_error, "{case}: {:?}", outcome.result);
                assert_eq!(appended, vec![&block], "{case}: the block is handed on");
                assert_eq!(
                    appended_in(agent.session()),
                    vec![block.clone()],
                    "{case}: the block is appended to the transcript"
                );
            }
            Some(names) => {
                assert!(
                    outcome.result.is_error,
                    "{case}: the answer is an error result: {:?}",
                    outcome.result
                );
                assert_says_the_blocks_were_not_kept(&case, &said, &names);
                assert!(
                    appended.is_empty(),
                    "{case}: no block is handed on to be appended"
                );
                assert_eq!(
                    appended_in(agent.session()),
                    Vec::new(),
                    "{case}: nothing of the block is appended to the transcript"
                );
            }
        }
        let faults = unreadable_leavings(&[], agent.session(), &[]);
        assert!(
            faults.is_empty(),
            "{case}: the session is written and read back: {}",
            faults.join(" ;; ")
        );
    }
}

/// A round with a call that waits for a callback suspends the turn, and the
/// round's effects are kept in the session document until the callback is
/// answered. The block of the round's other call is checked where that
/// call's outcome enters, in front of the staging: a block the session
/// cannot keep is in neither the staged batch nor the transcript, the staged
/// result of its call is the tool error, and the suspended session, the
/// session after the callback is answered and the session at the end are
/// written and read back.
#[tokio::test]
async fn a_suspended_turn_stages_no_appended_block_the_session_cannot_keep() {
    for (case, block, names) in appended_blocks() {
        let client = ScriptedClient::new(vec![
            Step::Tools(vec![("call-1", APPENDS, "{}"), ("call-2", ASKS, "{}")]),
            Step::Answer("done"),
        ]);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = agent_appending(&client, block.clone(), &checkpointer).await;
        let first = agent.run("start".into()).await;
        assert!(
            matches!(first, Err(AgentError::CallbackPending { .. })),
            "{case}: the turn is suspended for the callback"
        );

        let faults = unreadable_leavings(&checkpointer.commits(), agent.session(), &[]);
        assert!(
            faults.is_empty(),
            "{case}: the suspended session is written and read back: {}",
            faults.join(" ;; ")
        );
        let staged = agent
            .session()
            .pending_callback_tool_batch()
            .unwrap_or_else(|error| panic!("{case}: the staged batch decodes: {error}"))
            .unwrap_or_else(|| panic!("{case}: a batch is staged"));
        let staged_blocks: Vec<&AssistantBlock> = staged
            .session_effects
            .iter()
            .filter_map(|effect| match effect {
                meerkat_core::SessionEffect::AppendAssistantBlocks { blocks } => Some(blocks),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(staged.completed_results.len(), 1, "{case}");
        let said = meerkat_core::types::text_content(&staged.completed_results[0].content);
        match &names {
            None => {
                assert!(!staged.completed_results[0].is_error, "{case}: {said}");
                assert_eq!(staged_blocks, vec![&block], "{case}: the block is staged");
            }
            Some(names) => {
                assert!(
                    staged.completed_results[0].is_error,
                    "{case}: the staged result is the tool error: {said}"
                );
                assert_says_the_blocks_were_not_kept(&case, &said, names);
                assert!(staged_blocks.is_empty(), "{case}: no block is staged");
            }
        }

        let applied = agent
            .apply_pending_callback_tool_results(vec![ToolResult::new(
                "call-2".to_string(),
                "approved".to_string(),
                false,
            )])
            .unwrap_or_else(|error| panic!("{case}: the callback's result is applied: {error}"));
        assert!(applied, "{case}: the staged batch was completed");
        let faults = unreadable_leavings(&[], agent.session(), &[]);
        assert!(
            faults.is_empty(),
            "{case}: the session after the callback is written and read back: {}",
            faults.join(" ;; ")
        );
        let resumed = agent
            .run_pending()
            .await
            .unwrap_or_else(|error| panic!("{case}: the run goes on to its end: {error}"));
        assert_eq!(resumed.text, "done", "{case}");
        let faults = unreadable_leavings(&checkpointer.commits(), agent.session(), &[]);
        assert!(
            faults.is_empty(),
            "{case}: everything the run leaves is written and read back: {}",
            faults.join(" ;; ")
        );
        assert_eq!(
            appended_in(agent.session()),
            if names.is_none() {
                vec![block]
            } else {
                Vec::new()
            },
            "{case}: the transcript holds the block only where the session keeps it"
        );
    }
}

/// The blocks an outcome appends are checked whatever its result holds. A
/// tool whose result the session cannot keep (host data with a reserved
/// key) and whose appended block it cannot keep either (provider content
/// nested past the bound) is answered with the tool error for its result,
/// and the block is not appended: a result that is refused does not let
/// its blocks pass unread.
#[tokio::test]
async fn an_outcome_whose_result_and_block_both_have_a_fault_appends_nothing() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", APPENDS, "{}")]),
        Step::Answer("done"),
    ]);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = agent_appending_with(
        &client,
        appended_content(arrays_nested(BOUND + 1)),
        Some(serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" })),
        &checkpointer,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let outcome = agent
        .run_with_events("start".into(), tx)
        .await
        .map(|result| result.text);
    let events = drain(&mut rx);

    let faults = unreadable_leavings(&checkpointer.commits(), agent.session(), &events);
    assert!(
        faults.is_empty(),
        "everything the round leaves is written and read back: {}",
        faults.join(" ;; ")
    );
    match &outcome {
        Ok(text) => assert_eq!(text, "done"),
        Err(error) => panic!("the turn goes on to its end: {error}"),
    }
    let results = tool_results(agent.session());
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(
        results[0].is_error,
        "the call is answered with a tool error: {:?}",
        results[0]
    );
    let said = meerkat_core::types::text_content(&results[0].content);
    assert!(
        said.contains("its host data uses a key that begins with `$serde_json::private::`"),
        "the tool error names the fault of the result: {said}"
    );
    assert!(
        !said.contains("private-notes") && !said.contains("RawValue"),
        "the tool error holds nothing of the result or the block: {said}"
    );
    assert!(
        results[0].host_metadata.is_empty(),
        "no host data is kept for the call"
    );
    assert_eq!(
        appended_in(agent.session()),
        Vec::new(),
        "nothing of the block is appended"
    );
}
